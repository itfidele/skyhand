//! Model files are installed explicitly. Raw voice audio is never persisted.
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
mod tts;
pub mod builtin;
pub use tts::speak;
const SHA: &str = "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f";
fn model() -> Result<PathBuf> {
    Ok(skyhand_core::store::home()?.join("ggml-tiny.en.bin"))
}
pub fn ready() -> bool {
    model().is_ok_and(|p| p.is_file())
}
pub fn download() -> Result<()> {
    let db = skyhand_core::store::Store::open()?;
    ensure!(
        !db.settings()?.local_only,
        "Local-only mode blocks downloads"
    );
    let path = model()?;
    let mut bytes = Vec::new();
    ureq::AgentBuilder::new()
        .https_only(true)
        .timeout(Duration::from_secs(300))
        .build()
        .get("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin")
        .call()
        .map_err(|_| anyhow::anyhow!("Speech model download failed"))?
        .into_reader()
        .take(80_000_000)
        .read_to_end(&mut bytes)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == SHA,
        "Speech model checksum mismatch"
    );
    let tmp = path.with_extension("download");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}
fn stream<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    tx: mpsc::SyncSender<Vec<f32>>,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(cfg.channels);
    Ok(device.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let mono = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame.iter().map(|v| v.to_sample::<f32>()).sum::<f32>() / channels as f32
                })
                .collect();
            let _ = tx.try_send(mono);
        },
        |_| {},
        None,
    )?)
}
fn resample(signal: &[f32], rate: u32) -> Vec<f32> {
    let step = rate as f64 / 16000.;
    (0..(signal.len() as f64 / step) as usize)
        .map(|i| {
            let p = i as f64 * step;
            let a = p as usize;
            let x = signal[a];
            x + (signal.get(a + 1).copied().unwrap_or(x) - x) * p.fract() as f32
        })
        .collect()
}
fn voiced(chunk: &[f32]) -> bool {
    chunk.iter().map(|v| v * v).sum::<f32>() > 0.0001 * chunk.len() as f32
}
pub fn listen(stop: Arc<AtomicBool>) -> Result<String> {
    ensure!(ready(), "Download speech recognition in Settings");
    let device = cpal::default_host()
        .default_input_device()
        .context("No input device")?;
    let config = device.default_input_config()?;
    let cfg = config.config();
    let rate = cfg.sample_rate.0;
    let (tx, rx) = mpsc::sync_channel(32);
    let mic = match config.sample_format() {
        SampleFormat::F32 => stream::<f32>(&device, &cfg, tx)?,
        SampleFormat::I16 => stream::<i16>(&device, &cfg, tx)?,
        SampleFormat::U16 => stream::<u16>(&device, &cfg, tx)?,
        _ => bail!("Unsupported microphone format"),
    };
    mic.play()?;
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut speech = None;
    while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(30) {
        if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(40)) {
            if voiced(&chunk) {
                speech = Some(Instant::now());
            }
            samples.extend_from_slice(&chunk);
        }
        if speech.is_some_and(|t| t.elapsed() > Duration::from_millis(1100)) {
            break;
        }
    }
    drop(mic);
    ensure!(speech.is_some(), "No speech detected");
    let mut mono = resample(&samples, rate);
    drop(samples);
    mono.resize(mono.len().max(16000), 0.);
    let ctx = WhisperContext::new_with_params(
        model()?.to_str().context("Model path")?,
        WhisperContextParameters::default(),
    )?;
    let mut state = ctx.create_state()?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some("en"));
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    state.full(params, &mono)?;
    let result = state
        .as_iter()
        .map(|segment| segment.to_string())
        .collect::<String>();
    ensure!(!result.trim().is_empty(), "No words recognized");
    Ok(result.trim().into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_noise_and_voice() {
        assert!(!voiced(&[0.005; 160]));
        assert!(voiced(&[0.03; 160]));
    }
    #[test]
    fn mono_rate() {
        assert_eq!(resample(&[1.; 480], 48000), vec![1.; 160]);
        assert!(resample(&[], 44100).is_empty());
    }
}
