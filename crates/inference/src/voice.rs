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
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};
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
struct Microphone {
    _stream: cpal::Stream,
    rate: u32,
    chunks: mpsc::Receiver<Vec<f32>>,
}
impl Microphone {
    /// `backlog` is how many chunks to keep while the caller is busy.
    fn open(backlog: usize) -> Result<Self> {
        ensure!(ready(), "Download speech recognition in Settings");
        let device = cpal::default_host()
            .default_input_device()
            .context("No input device")?;
        let config = device.default_input_config()?;
        let cfg = config.config();
        let (tx, chunks) = mpsc::sync_channel(backlog);
        let stream = match config.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, &cfg, tx)?,
            SampleFormat::I16 => stream::<i16>(&device, &cfg, tx)?,
            SampleFormat::U16 => stream::<u16>(&device, &cfg, tx)?,
            _ => bail!("Unsupported microphone format"),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            rate: cfg.sample_rate.0,
            chunks,
        })
    }
}

/// Loading the model takes longer than a short command, so keep it loaded.
struct Recognizer(WhisperState);
impl Recognizer {
    fn load() -> Result<Self> {
        let ctx = WhisperContext::new_with_params(
            model()?.to_str().context("Model path")?,
            WhisperContextParameters::default(),
        )?;
        Ok(Self(ctx.create_state()?))
    }
    /// `hint` is example text that makes the listed words more likely.
    fn text(&mut self, samples: &[f32], rate: u32, hint: &str) -> Result<String> {
        let mut mono = resample(samples, rate);
        mono.resize(mono.len().max(16000), 0.);
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("en"));
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        if !hint.is_empty() {
            params.set_initial_prompt(hint);
            params.set_no_context(true);
            params.set_suppress_nst(true);
        }
        self.0.full(params, &mono)?;
        let text = self
            .0
            .as_iter()
            // The model invents words for background noise and marks them.
            .filter(|segment| hint.is_empty() || segment.no_speech_probability() < 0.6)
            .map(|segment| segment.to_string())
            .collect::<String>();
        Ok(text.trim().into())
    }
}

/// Record one task and stop at the first long pause.
pub fn listen(stop: Arc<AtomicBool>) -> Result<String> {
    let mic = Microphone::open(32)?;
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut speech = None;
    while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(30) {
        if let Ok(chunk) = mic.chunks.recv_timeout(Duration::from_millis(40)) {
            if voiced(&chunk) {
                speech = Some(Instant::now());
            }
            samples.extend_from_slice(&chunk);
        }
        if speech.is_some_and(|t| t.elapsed() > Duration::from_millis(1100)) {
            break;
        }
    }
    let rate = mic.rate;
    drop(mic);
    ensure!(speech.is_some(), "No speech detected");
    let text = Recognizer::load()?.text(&samples, rate, "")?;
    ensure!(!text.is_empty(), "No words recognized");
    Ok(text)
}

/// Cuts a live signal into phrases at each short pause. It counts samples
/// instead of reading a clock, so a busy computer cannot split a phrase.
struct Phrases {
    rate: usize,
    samples: Vec<f32>,
    speech: usize,
    quiet: usize,
    /// The level of steady background sound, such as a fan.
    floor: f32,
}
impl Phrases {
    fn new(rate: u32) -> Self {
        Self {
            rate: rate as usize,
            samples: Vec::new(),
            speech: 0,
            quiet: 0,
            floor: 0.,
        }
    }
    fn push(&mut self, chunk: &[f32]) -> Option<Vec<f32>> {
        if chunk.is_empty() {
            return None;
        }
        let level = (chunk.iter().map(|v| v * v).sum::<f32>() / chunk.len() as f32).sqrt();
        // Drop to a quieter level at once and rise over many seconds, so the
        // gaps inside a sentence keep speech from counting as background.
        let seconds = chunk.len() as f32 / self.rate as f32;
        self.floor = level.min(self.floor + (level - self.floor) * (seconds / 20.).min(1.));
        self.samples.extend_from_slice(chunk);
        if level > 0.01_f32.max(self.floor * 2.5) {
            self.speech += chunk.len();
            self.quiet = 0;
        } else {
            self.quiet += chunk.len();
        }
        if self.speech == 0 {
            // Keep a little sound from before the first loud chunk. Words often
            // start softly.
            let keep = self.rate * 3 / 10;
            self.samples
                .drain(..self.samples.len().saturating_sub(keep));
            return None;
        }
        if self.quiet < self.rate * 6 / 10 && self.samples.len() < self.rate * 30 {
            return None;
        }
        self.quiet = 0;
        let phrase = std::mem::take(&mut self.samples);
        // A key press or a tap on the desk is shorter than any word.
        (std::mem::take(&mut self.speech) >= self.rate / 10).then_some(phrase)
    }
}

/// Words that voice control expects. Without them, the small model confuses
/// short commands with everyday words, such as “Copy” with “Coffee”.
const HINT: &str = "Voice commands: Scroll down. Click Search. Open Safari. Type hello. Go back. New tab. Press Escape. Select all. Copy. Paste. Undo. Guide mode. Control mode. Emergency stop. Stop listening.";

/// Keep listening until `stop` is set. Calls `hear` with each phrase. Audio
/// stays in memory and is dropped after it is transcribed.
pub fn control(stop: &AtomicBool, mut hear: impl FnMut(String)) -> Result<()> {
    let mut recognizer = Recognizer::load()?;
    // Enough for speech that continues while the last phrase is transcribed.
    let mic = Microphone::open(1024)?;
    let mut phrases = Phrases::new(mic.rate);
    let started = Instant::now();
    let mut last = started;
    let mut silent = true;
    while !stop.load(Ordering::Acquire) {
        let Ok(chunk) = mic.chunks.recv_timeout(Duration::from_millis(100)) else {
            ensure!(
                last.elapsed() < Duration::from_secs(5),
                "The microphone stopped. Check the input device and start again."
            );
            continue;
        };
        last = Instant::now();
        // Without permission, macOS delivers exact zeros instead of an error.
        silent &= chunk.iter().all(|v| *v == 0.);
        ensure!(
            !silent || started.elapsed() < Duration::from_secs(20),
            "No sound from the microphone. Check Microphone in Permissions."
        );
        if let Some(phrase) = phrases.push(&chunk) {
            let text = recognizer.text(&phrase, mic.rate, HINT)?;
            if !text.is_empty() && !stop.load(Ordering::Acquire) {
                hear(text);
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_noise_and_voice() {
        assert!(!voiced(&[0.005; 160]));
        assert!(voiced(&[0.03; 160]));
    }
    /// Feed a signal in 10 ms chunks and return the length of each phrase in ms.
    fn phrases(parts: &[(f32, usize)]) -> Vec<usize> {
        let mut cutter = Phrases::new(16000);
        let mut found = Vec::new();
        for (level, ms) in parts {
            for _ in 0..ms / 10 {
                // A square wave has an RMS level equal to its amplitude.
                let chunk: Vec<f32> = (0..160)
                    .map(|i| if i % 2 == 0 { *level } else { -level })
                    .collect();
                found.extend(cutter.push(&chunk).map(|p| p.len() / 16));
            }
        }
        found
    }
    #[test]
    fn pauses_separate_phrases() {
        // Two commands, the second with a short gap between its words.
        let found = phrases(&[
            (0.001, 1000),
            (0.1, 500),
            (0.001, 1000),
            (0.1, 400),
            (0.001, 300),
            (0.1, 400),
            (0.001, 1000),
        ]);
        assert_eq!(found.len(), 2, "{found:?}");
        // Each keeps the sound just before it and the pause after it.
        assert!((1300..=1500).contains(&found[0]), "{found:?}");
        assert!((1900..=2100).contains(&found[1]), "{found:?}");
    }
    #[test]
    fn taps_and_steady_noise_are_not_phrases() {
        assert!(phrases(&[(0.001, 500), (0.5, 20), (0.001, 2000)]).is_empty());
        assert!(phrases(&[(0., 5000)]).is_empty());
        // A fan that is louder than the fixed limit still lets commands end.
        let found = phrases(&[
            (0.02, 60000),
            (0.2, 500),
            (0.02, 1000),
            (0.2, 500),
            (0.02, 1000),
        ]);
        assert!(
            found[found.len() - 2..].iter().all(|ms| *ms < 1500),
            "{found:?}"
        );
    }
    #[test]
    fn mono_rate() {
        assert_eq!(resample(&[1.; 480], 48000), vec![1.; 160]);
        assert!(resample(&[], 44100).is_empty());
    }
}
