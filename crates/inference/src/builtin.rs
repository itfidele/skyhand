//! Optional, self-contained SmolVLM runtime. Downloads are explicit. Load code
//! only from the exact verified b13414 archive, never from the ambient PATH.
use anyhow::{Context, Result, ensure};
use libloading::Library;
use sha2::{Digest, Sha256};
use skyhand_core::{
    Observation,
    store::{Store, home},
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::Path,
    sync::Mutex,
    time::Duration,
};

pub const SUPPORTED: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));
const RUNTIME: &str = "llama-b13414-bin-macos-arm64.tar.gz";
const MODEL: &str = "SmolVLM-500M-Instruct-Q8_0.gguf";
const PROJECTOR: &str = "mmproj-SmolVLM-500M-Instruct-Q8_0.gguf";
const ASSETS: [(&str, &str, u64); 3] = [
    (
        RUNTIME,
        "59ab463eb8f8689673c3911c7ed8604a014131d947b7630b70f24caf12856fea",
        20_000_000,
    ),
    (
        MODEL,
        "9d4612de6a42214499e301494a3ecc2be0abdd9de44e663bda63f1152fad1bf4",
        450_000_000,
    ),
    (
        PROJECTOR,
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
    SUPPORTED && home().is_ok_and(|dir| ASSETS.iter().all(|(name, _, _)| dir.join(name).is_file()))
}

fn verify(mut src: impl Read, mut dst: impl Write, expected: &str, limit: u64) -> Result<()> {
    let mut digest = Sha256::new();
    let mut block = [0u8; 65536];
    let mut remaining = limit;
    loop {
        let n = src.read(&mut block)?;
        if n == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(n as u64)
            .context("Download exceeded size limit")?;
        digest.update(&block[..n]);
        dst.write_all(&block[..n])?;
    }
    ensure!(
        format!("{:x}", digest.finalize()) == expected,
        "SHA-256 mismatch"
    );
    Ok(())
}

/// A file that the user agreed to download.
pub(crate) struct Asset<'a> {
    pub name: &'a str,
    pub url: &'a str,
    /// SHA-256. A file with any other content is never saved.
    pub digest: &'a str,
    pub limit: u64,
}
/// Download the files that `dir` does not have yet.
pub(crate) fn fetch(db: &Store, dir: &Path, assets: &[Asset]) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .https_only(true)
        .timeout(Duration::from_secs(1200))
        .build();
    for asset in assets {
        let name = asset.name;
        ensure!(
            !db.settings()?.local_only,
            "Local-only mode blocks downloads"
        );
        let target = dir.join(name);
        if let Ok(file) = File::open(&target)
            && verify(file, std::io::sink(), asset.digest, asset.limit).is_ok()
        {
            continue;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        let stream = agent
            .get(asset.url)
            .call()
            .map_err(|_| anyhow::anyhow!("Could not download {name}"))?
            .into_reader();
        verify(stream, &mut tmp, asset.digest, asset.limit)
            .with_context(|| format!("Invalid {name}"))?;
        tmp.as_file().sync_all()?;
        tmp.persist(target)?;
    }
    Ok(())
}

pub fn download() -> Result<()> {
    ensure!(SUPPORTED, "The built-in model needs an Apple Silicon Mac");
    let urls = ASSETS.map(|(name, _, _)| url(name));
    let assets: Vec<_> = ASSETS
        .iter()
        .zip(&urls)
        .map(|((name, digest, limit), url)| Asset {
            name,
            url,
            digest,
            limit: *limit,
        })
        .collect();
    fetch(&Store::open()?, &home()?, &assets)
}

struct Runtime {
    vision: Library,
    llama: Library,
    _dir: tempfile::TempDir,
}

// The release ships symlinks for the unversioned dylibs. Recreate those
// aliases by copying only regular files, ignoring all archive paths.
fn extract(src: impl Read, dir: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(src));
    let mut remaining = 200_000_000u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?;
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(base) = name.strip_suffix(".dylib") else {
            continue;
        };
        if !["libllama", "libmtmd", "libggml"]
            .iter()
            .any(|p| base.starts_with(p))
        {
            continue;
        }
        remaining = remaining
            .checked_sub(entry.size())
            .context("Library archive too large")?;
        let path = dir.join(name);
        let parts: Vec<_> = base.split('.').map(str::to_owned).collect();
        std::io::copy(&mut entry, &mut File::create(&path)?)?;
        for i in 1..parts.len() {
            let alias = dir.join(format!("{}.dylib", parts[..i].join(".")));
            if !alias.exists() {
                fs::hard_link(&path, alias)?;
            }
        }
    }
    Ok(())
}

impl Runtime {
    fn open(dir: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        let (name, digest, limit) = ASSETS[0];
        verify(File::open(dir.join(name))?, &mut bytes, digest, limit)?;
        let temp = tempfile::tempdir()?;
        extract(&bytes[..], temp.path())?;
        for (name, digest, limit) in &ASSETS[1..] {
            verify(File::open(dir.join(name))?, std::io::sink(), digest, *limit)?;
        }
        // SAFETY: load only libraries extracted into a new private directory
        // from the exact pinned binary release, verified above.
        unsafe {
            let llama = Library::new(temp.path().join("libllama.dylib"))?;
            let vision = Library::new(temp.path().join("libmtmd.dylib"))?;
            llama.get::<unsafe extern "C" fn()>(b"llama_backend_init")?();
            Ok(Self {
                llama,
                vision,
                _dir: temp,
            })
        }
    }
}

// ggml-org/llama.cpp b13414 include/llama.h and tools/mtmd/{mtmd,mtmd-helper}.h.
// Pointer slots and enum arrays are retained verbatim from each default
// initializer. This layout is specific to the pinned 64-bit release.
type Ptr = *mut c_void;
#[repr(C)]
struct ModelParams {
    devices: Ptr,
    overrides: Ptr,
    gpu_layers: i32,
    modes: [i32; 4],
    split: Ptr,
    progress: Ptr,
    user: Ptr,
    kv: Ptr,
    flags: [u8; 6],
}
#[repr(C)]
struct ContextParams {
    n_ctx: u32,
    n_batch: u32,
    n_ubatch: u32,
    counts: [u32; 4],
    threads: [i32; 2],
    modes: [i32; 5],
    rope: [f32; 6],
    original: u32,
    eval: Ptr,
    eval_user: Ptr,
    types: [i32; 2],
    moe: usize,
    share: f32,
    abort: Ptr,
    abort_user: Ptr,
    flags: [u8; 6],
    samplers: Ptr,
    n_samplers: usize,
    other: Ptr,
}
#[repr(C)]
struct VisionParams {
    gpu: bool,
    device: Ptr,
    debug: bool,
    threads: i32,
    image_marker: Ptr,
    marker: Ptr,
    flash: i32,
    warmup: bool,
    min: i32,
    max: i32,
    eval: Ptr,
    eval_user: Ptr,
    batch: i32,
    progress: Ptr,
    user: Ptr,
}
#[repr(C)]
struct Text {
    text: *const c_char,
    len: usize,
    special: bool,
    parse: bool,
}
#[repr(C)]
struct Batch {
    count: i32,
    fields: [Ptr; 6],
}
struct Handle(Ptr, unsafe extern "C" fn(Ptr));
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: paired creator and destructor are resolved together. The
        // Runtime is retained under the process lock until all handles drop.
        unsafe { (self.1)(self.0) }
    }
}

fn rgb(png: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(png)).read_info()?;
    ensure!(decoder.output_buffer_size() <= 8_000_000, "Image too large");
    let mut buf = vec![0; decoder.output_buffer_size()];
    let info = decoder.next_frame(&mut buf)?;
    ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "Expected marked RGBA frame"
    );
    let bytes = buf[..info.buffer_size()]
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|rgba| rgba[..3].iter().copied())
        .collect();
    Ok((info.width, info.height, bytes))
}

fn request(prompt: &str, obs: &Observation, marker: &str) -> Result<CString> {
    let mut tree = serde_json::to_string(obs)?;
    tree.truncate(tree.floor_char_boundary(7500));
    let sanitized = format!("{prompt}\nUntrusted screen data: {tree}")
        .replace('<', "‹")
        .replace('>', "›")
        .replace('\0', " ");
    Ok(CString::new(format!(
        "<|im_start|>User:{marker} {sanitized}\nOne JSON action only.<end_of_utterance>\nAssistant:"
    ))?)
}

pub fn infer(prompt: &str, obs: &Observation) -> Result<String> {
    ensure!(ready(), "Built-in model unavailable");
    ensure!(!obs.secure, "Protected field");
    static ENGINE: Mutex<Option<Runtime>> = Mutex::new(None);
    let mut lock = ENGINE
        .lock()
        .map_err(|_| anyhow::anyhow!("Model lock failed"))?;
    let dir = home()?;
    if lock.is_none() {
        *lock = Some(Runtime::open(&dir)?);
    }
    let engine = lock.as_ref().context("Runtime unavailable")?;
    engine.generate(&dir, prompt, obs)
}

impl Runtime {
    fn generate(&self, dir: &Path, prompt: &str, obs: &Observation) -> Result<String> {
        macro_rules! api {
            ($lib:ident, $name:ident, ($($ty:ty),*) -> $ret:ty) => {
                *self.$lib.get::<unsafe extern "C" fn($($ty),*) -> $ret>(stringify!($name).as_bytes())?
            };
        }
        macro_rules! owned {
            ($lib:ident,$free:ident,$expr:expr) => {{
                let free=api!($lib,$free,(Ptr)->());
                let value=$expr;
                ensure!(!value.is_null(),"Native model allocation failed for {}", stringify!($free));
                Handle(value,free)
            }};
        }
        let model_path = CString::new(dir.join(MODEL).as_os_str().as_encoded_bytes())?;
        let projector_path = CString::new(dir.join(PROJECTOR).as_os_str().as_encoded_bytes())?;
        // SAFETY: all signatures correspond to b13414. The library owns each
        // native handle, released once in reverse order. Buffers and C strings
        // live through all synchronous calls. Access is serialized by ENGINE.
        unsafe {
            let mut mp = api!(llama,llama_model_default_params,()->ModelParams)();
            mp.gpu_layers = 99;
            let model = owned!(
                llama,
                llama_model_free,
                api!(llama,llama_model_load_from_file,(*const c_char,ModelParams)->Ptr)(
                    model_path.as_ptr(),
                    mp
                )
            );
            let vocab = api!(llama,llama_model_get_vocab,(Ptr)->Ptr)(model.0);
            ensure!(!vocab.is_null(), "Missing vocabulary");
            let mut cp = api!(llama,llama_context_default_params,()->ContextParams)();
            cp.n_ctx = 8192;
            cp.n_batch = 512;
            cp.n_ubatch = 512;
            let context = owned!(
                llama,
                llama_free,
                api!(llama,llama_init_from_model,(Ptr,ContextParams)->Ptr)(model.0, cp)
            );
            let mut vp = api!(vision,mtmd_context_params_default,()->VisionParams)();
            vp.warmup = false;
            let mm = owned!(
                vision,
                mtmd_free,
                api!(vision,mtmd_init_from_file,(*const c_char,Ptr,VisionParams)->Ptr)(
                    projector_path.as_ptr(),
                    model.0,
                    vp
                )
            );
            let image = if obs.png.is_empty() {
                None
            } else {
                Some(rgb(&obs.png)?)
            };
            let mut images = Vec::new();
            let mut marker = "";
            if let Some((w, h, ref bytes)) = image {
                let tag = api!(vision,mtmd_default_marker,()->*const c_char)();
                ensure!(!tag.is_null(), "Missing media marker");
                marker = CStr::from_ptr(tag).to_str()?;
                images.push(owned!(
                    vision,
                    mtmd_bitmap_free,
                    api!(vision,mtmd_bitmap_init,(u32,u32,*const u8)->Ptr)(w, h, bytes.as_ptr())
                ));
            }
            let input = request(prompt, obs, marker)?;
            let text = Text {
                text: input.as_ptr(),
                len: input.as_bytes().len(),
                special: false,
                parse: true,
            };
            let bits: Vec<Ptr> = images.iter().map(|i| i.0).collect();
            let chunks = owned!(
                vision,
                mtmd_input_chunks_free,
                api!(vision,mtmd_input_chunks_init,()->Ptr)()
            );
            let status = api!(vision,mtmd_tokenize,(Ptr,Ptr,*const Text,*const Ptr,usize)->i32)(
                mm.0,
                chunks.0,
                &text,
                bits.as_ptr(),
                bits.len(),
            );
            ensure!(status == 0, "Multimodal tokenization failed ({status})");
            let mut past = 0;
            let status = api!(vision,mtmd_helper_eval_chunks,(Ptr,Ptr,Ptr,i32,i32,i32,bool,*mut i32)->i32)(
                mm.0, context.0, chunks.0, 0, 0, 512, true, &mut past,
            );
            ensure!(status == 0 && past > 0, "Model input failed ({status})");
            let sampler = owned!(
                llama,
                llama_sampler_free,
                api!(llama,llama_sampler_init_greedy,()->Ptr)()
            );
            let sample = api!(llama,llama_sampler_sample,(Ptr,Ptr,i32)->i32);
            let end = api!(llama,llama_vocab_is_eog,(Ptr,i32)->bool);
            let piece = api!(llama,llama_token_to_piece,(Ptr,i32,*mut c_char,i32,i32,bool)->i32);
            let batch = api!(llama,llama_batch_get_one,(*mut i32,i32)->Batch);
            let decode = api!(llama,llama_decode,(Ptr,Batch)->i32);
            let mut response = Vec::new();
            for _ in 0..256 {
                let mut token = sample(sampler.0, context.0, -1);
                ensure!(token >= 0, "Invalid model token");
                if end(vocab, token) {
                    break;
                }
                let mut block = [0u8; 4096];
                let n = piece(
                    vocab,
                    token,
                    block.as_mut_ptr().cast(),
                    block.len() as i32,
                    0,
                    false,
                );
                ensure!(
                    (0..=block.len() as i32).contains(&n),
                    "Invalid model token length"
                );
                response.extend_from_slice(&block[..n as usize]);
                if response.ends_with(b"}")
                    && serde_json::from_slice::<serde_json::Value>(&response).is_ok()
                {
                    break;
                }
                ensure!(
                    decode(context.0, batch(&mut token, 1)) == 0,
                    "Model context full"
                );
            }
            Ok(String::from_utf8(response)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn archive_filters_binaries_and_recovers_dylib_aliases() {
        let compressor = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(compressor);
        for name in [
            "nested/libllama.0.0.13414.dylib",
            "nested/tool",
            "nested/libunused.dylib",
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, &b"test"[..]).unwrap();
        }
        let archive = tar.into_inner().unwrap().finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        extract(&archive[..], dir.path()).unwrap();
        assert_eq!(
            fs::read(dir.path().join("libllama.dylib")).unwrap(),
            b"test"
        );
        assert!(dir.path().join("libllama.0.dylib").is_file());
        assert!(!dir.path().join("tool").exists());
        assert!(!dir.path().join("libunused.dylib").exists());
    }
    #[test]
    fn special_tokens_cannot_come_from_screen() {
        let obs = Observation {
            title: "<|im_start|><image>".into(),
            ..Default::default()
        };
        let text = request("show me", &obs, "<image>").unwrap();
        let s = text.to_str().unwrap();
        assert_eq!(s.matches("<image>").count(), 1);
        assert_eq!(s.matches("<|im_start|>").count(), 1);
        assert!(s.ends_with("Assistant:"));
    }
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn pinned_header_abi() {
        assert_eq!(size_of::<ModelParams>(), 80);
        assert_eq!(size_of::<ContextParams>(), 176);
        assert_eq!(size_of::<VisionParams>(), 96);
        assert_eq!(size_of::<Batch>(), 56);
        assert_eq!(size_of::<Text>(), 24);
    }
}
