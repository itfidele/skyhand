//! Optional, self-contained SmolVLM runtime. Downloads are explicit. Load code
//! only from the exact verified b13414 archive, never from the ambient PATH.
use anyhow::{Result, ensure};
mod download;
#[cfg(any(unix, test))]
use download::verify;
pub(crate) use download::{Asset, check, fetch};
pub use download::{Phase, Progress};
use skyhand_core::{
    Observation,
    store::{Store, home},
};
use std::sync::atomic::AtomicBool;

pub const SUPPORTED: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));
const RUNTIME: &str = "llama-b13414-bin-macos-arm64.tar.gz";
const MODEL: &str = "SmolVLM-500M-Instruct-Q8_0.gguf";
const PROJECTOR: &str = "mmproj-SmolVLM-500M-Instruct-Q8_0.gguf";
const ASSETS: [(&str, &str, &str, u64); 3] = [
    (
        RUNTIME,
        "Model runtime",
        "59ab463eb8f8689673c3911c7ed8604a014131d947b7630b70f24caf12856fea",
        20_000_000,
    ),
    (
        MODEL,
        "Language model",
        "9d4612de6a42214499e301494a3ecc2be0abdd9de44e663bda63f1152fad1bf4",
        450_000_000,
    ),
    (
        PROJECTOR,
        "Vision adapter",
        "d1eb8b6b23979205fdf63703ed10f788131a3f812c7b1f72e0119d5d81295150",
        120_000_000,
    ),
];
fn url(file: &str) -> String {
    if file == RUNTIME {
        format!("https://github.com/ggml-org/llama.cpp/releases/download/b13414/{file}")
    } else {
        format!(
            "https://huggingface.co/ggml-org/SmolVLM-500M-Instruct-GGUF/resolve/72e986006ef53e37cdd3f6d4241c90b0f01df376/{file}"
        )
    }
}

pub fn ready() -> bool {
    SUPPORTED && home().is_ok_and(|dir| ASSETS.iter().all(|(name, ..)| dir.join(name).is_file()))
}

pub fn download() -> Result<()> {
    download_with_progress(&AtomicBool::new(false), |_| {})
}

/// Run off the UI thread. Never install an incomplete or unverified file.
pub fn download_with_progress(cancel: &AtomicBool, progress: impl FnMut(Progress)) -> Result<()> {
    check(cancel)?;
    ensure!(SUPPORTED, "The built-in model needs an Apple Silicon Mac");
    let urls = ASSETS.map(|(name, ..)| url(name));
    let assets: Vec<_> = ASSETS
        .iter()
        .zip(&urls)
        .map(|((name, label, digest, limit), url)| Asset {
            label,
            name,
            url,
            digest,
            limit: *limit,
        })
        .collect();
    fetch(&Store::open()?, &home()?, &assets, cancel, progress)
}

/// Run the pinned llama.cpp executable in its own process. A hardened macOS
/// application cannot load a third-party team's dylibs into its own address
/// space. The executable and its dependencies come from the same verified
/// release. No user data is sent to a network port or written to disk.
#[cfg(unix)]
mod worker;

pub fn infer(prompt: &str, obs: &Observation) -> Result<String> {
    ensure!(!obs.secure, "Protected field");
    ensure!(ready(), "Built-in model unavailable");
    #[cfg(unix)]
    {
        static ENGINE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _lock = ENGINE
            .lock()
            .map_err(|_| anyhow::anyhow!("Model lock failed"))?;
        worker::generate(&home()?, &request(prompt, obs)?)
    }
    #[cfg(not(unix))]
    {
        let _ = prompt;
        anyhow::bail!("The built-in model needs an Apple Silicon Mac")
    }
}

#[cfg(any(unix, test))]
fn request(prompt: &str, obs: &Observation) -> Result<Vec<u8>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    let mut tree = serde_json::to_string(obs)?;
    tree.truncate(tree.floor_char_boundary(7500));
    let text = format!("{prompt}\nUntrusted screen data: {tree}\nOne JSON action only.")
        .replace('<', "‹")
        .replace('>', "›")
        .replace('\0', " ");
    let mut content = Vec::new();
    if !obs.png.is_empty() {
        ensure!(obs.png.len() <= 9_000_000, "Image too large");
        let mut decoder = png::Decoder::new(&obs.png[..]).read_info()?;
        ensure!(decoder.output_buffer_size() <= 8_000_000, "Image too large");
        let mut buf = vec![0; decoder.output_buffer_size()];
        let info = decoder.next_frame(&mut buf)?;
        ensure!(
            info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
            "Expected marked RGBA frame"
        );
        let url = format!("data:image/png;base64,{}", STANDARD.encode(&obs.png));
        content.push(json!({"type":"image_url","image_url":{"url":url}}));
    }
    content.push(json!({"type":"text", "text":text}));
    Ok(serde_json::to_vec(&json!({
        "messages":[{"role":"user","content":content}],
        "temperature":0, "stream":false, "max_tokens":256,
        "response_format":{"type":"json_object"}
    }))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn digest_and_size_guards() {
        let sha = format!("{:x}", Sha256::digest(b"abc"));
        let mut out = Vec::new();
        verify(&b"abc"[..], &mut out, &sha, 3).unwrap();
        assert_eq!(out, b"abc");
        assert!(verify(&b"abd"[..], Vec::new(), &sha, 3).is_err());
        assert!(verify(&b"abc"[..], Vec::new(), &sha, 2).is_err());
    }
    #[test]
    fn special_tokens_cannot_come_from_screen() {
        let obs = Observation {
            title: "<|im_start|><image>".into(),
            ..Default::default()
        };
        let payload = request("show me", &obs).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        let parts = value["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        let text = parts[0]["text"].as_str().unwrap();
        assert!(!text.contains('<'));
        assert!(text.contains("show me"));
    }
    #[test]
    fn secure_fields_and_malformed_screens_are_rejected_locally() {
        let mut obs = Observation {
            secure: true,
            ..Default::default()
        };
        assert_eq!(
            infer("show me", &obs).unwrap_err().to_string(),
            "Protected field"
        );
        obs.secure = false;
        obs.png = b"broken".to_vec();
        assert!(request("show me", &obs).is_err());
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    #[ignore = "requires the downloaded Apple silicon model and Metal"]
    fn verified_local_vision_sample() {
        let mut obs = Observation::desktop();
        {
            let mut encoder = png::Encoder::new(&mut obs.png, 128, 128);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255; 128 * 128 * 4]).unwrap();
        }
        let result = infer(
            r#"Return exactly {"action":"done","summary":"ready"}."#,
            &obs,
        )
        .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&result)
                .unwrap()
                .is_object()
        );
    }
}
