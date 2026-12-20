//! Speech recognition with Whisper, and speech detection with Silero. Both
//! run on this computer, in whisper.cpp.
use super::{Detector, RATE, Recognizer, WINDOW, Words};
use crate::builtin::{Asset, Progress, check, fetch};
use anyhow::{Context, Result, ensure};
use skyhand_core::store::{Store, home};
use std::{
    path::PathBuf,
    sync::{Condvar, Mutex, atomic::AtomicBool},
    time::Duration,
};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams,
};
const WORDS: Asset<'static> = Asset {
    label: "Speech recognition",
    name: "ggml-base.en-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin",
    digest: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
    limit: 70_000_000,
};
const SPEECH: Asset<'static> = Asset {
    label: "Voice detection",
    name: "ggml-silero-v6.2.0.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin",
    digest: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
    limit: 2_000_000,
};
/// Other Macs, Windows and Linux use the processor.
const GPU: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

fn path(asset: &Asset) -> Result<PathBuf> {
    Ok(home()?.join(asset.name))
}
pub fn ready() -> bool {
    [&WORDS, &SPEECH]
        .into_iter()
        .all(|asset| path(asset).is_ok_and(|p| p.is_file()))
}
pub fn download() -> Result<()> {
    download_with_progress(&AtomicBool::new(false), |_| {})
}
pub fn download_with_progress(cancel: &AtomicBool, progress: impl FnMut(Progress)) -> Result<()> {
    check(cancel)?;
    let dir = home()?;
    fetch(&Store::open()?, &dir, &[WORDS, SPEECH], cancel, progress)?;
    check(cancel)?;
    // The first use prepares the graphics processor, which can take 10 seconds.
    // Do that now instead of when the user wants to speak.
    engine()?;
    check(cancel)?;
    // Earlier versions used this model.
    let _ = std::fs::remove_file(dir.join("ggml-tiny.en.bin"));
    Ok(())
}
/// Make the next start fast, also after an update. Call this off the main
/// thread when the app opens.
pub fn prepare() {
    if GPU && ready() {
        let _ = engine();
    }
}
/// The speech engine that Skyhand uses.
pub fn engine() -> Result<(Box<dyn Recognizer>, Box<dyn Detector>)> {
    ensure!(ready(), "Download speech recognition in Settings");
    // Whisper otherwise prints its progress.
    whisper_rs::install_logging_hooks();
    Ok((Box::new(Whisper::load()?), Box::new(Silero::load()?)))
}

/// Counts the engines in use.
static ENGINES: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
struct InUse;
impl InUse {
    fn new() -> Self {
        *ENGINES.0.lock().unwrap() += 1;
        Self
    }
}
impl Drop for InUse {
    fn drop(&mut self) {
        *ENGINES.0.lock().unwrap() -= 1;
        ENGINES.1.notify_all();
    }
}
/// Call this before the app quits, after it told everything to stop. On a Mac,
/// an engine that still holds the graphics processor at that point aborts the
/// process, and the system reports a crash.
pub fn finish() {
    let engines = ENGINES.0.lock().unwrap();
    let limit = Duration::from_secs(1);
    let (engines, _) = ENGINES
        .1
        .wait_timeout_while(engines, limit, |n| *n > 0)
        .unwrap();
    if *engines > 0 {
        // It is still loading. Leave without the cleanup that would abort.
        // SAFETY: this ends the process and never returns.
        #[cfg(unix)]
        unsafe {
            libc::_exit(0)
        }
    }
}

/// The count goes down after the model is gone, so it has to come last.
struct Whisper(WhisperState, InUse);
impl Whisper {
    fn load() -> Result<Self> {
        let used = InUse::new();
        let mut params = WhisperContextParameters::default();
        params.use_gpu(GPU);
        let path = path(&WORDS)?;
        let context = WhisperContext::new_with_params(path.to_str().context("Model path")?, params)
            .context("Speech recognition did not start")?;
        let mut whisper = Self(context.create_state()?, used);
        // The first pass is slower than the rest.
        whisper.text(&[], "")?;
        Ok(whisper)
    }
}
impl Recognizer for Whisper {
    fn text(&mut self, samples: &[f32], hint: &str) -> Result<Words> {
        // Whisper hears nothing in less than a second of sound.
        let mut samples = samples.to_vec();
        samples.resize(samples.len().max(RATE), 0.);
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("en"));
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        params.set_n_threads(4);
        // Each pass starts over, and takes one attempt of limited length. A
        // model that starts to repeat itself must not hold up the next pass.
        params.set_no_context(true);
        params.set_suppress_nst(true);
        params.set_temperature_inc(0.);
        params.set_max_tokens(16 + (samples.len() / RATE * 8) as i32);
        if !hint.is_empty() {
            params.set_initial_prompt(hint);
        }
        self.0.full(params, &samples)?;
        let mut text = String::new();
        let (mut sum, mut count) = (0., 0.);
        for segment in self.0.as_iter() {
            // The model invents words for background noise and marks them.
            if !hint.is_empty() && segment.no_speech_probability() >= 0.6 {
                continue;
            }
            text.push_str(&segment.to_string());
            for token in (0..segment.n_tokens()).filter_map(|i| segment.get_token(i)) {
                // Others are punctuation, or times such as “[_TT_42]”.
                let spoken = |t: &str| !t.starts_with("[_") && t.contains(char::is_alphanumeric);
                if token.to_str().is_ok_and(spoken) {
                    sum += token.token_probability().max(1e-6).ln();
                    count += 1.;
                }
            }
        }
        let text = words(&text);
        Ok(Words {
            text: if hint.is_empty() {
                text.into()
            } else {
                once(text)
            },
            sure: count > 0. && (sum / count).exp() >= SURE,
        })
    }
}
/// How likely the average word has to be. Speech is usually far above this.
/// The words that Whisper hears in music are below it.
const SURE: f32 = 0.4;

/// Whisper describes other sounds in brackets, and can start with a stray
/// period.
fn words(text: &str) -> &str {
    let text = text.trim().trim_start_matches(['.', ',', '-', '…', ' ']);
    let sound = text.starts_with(['[', '(', '*', '♪']);
    if sound || !text.contains(char::is_alphanumeric) {
        return "";
    }
    text
}
/// Whisper sometimes repeats a short command, such as “Go back. Go back.”
fn once(text: &str) -> String {
    let mut sentences: Vec<_> = text.split_inclusive(['.', '!', '?']).collect();
    let plain = |s: &str| {
        s.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    sentences.dedup_by(|next, last| !plain(next).is_empty() && plain(next) == plain(last));
    sentences.concat()
}

/// What the detector hears before the newest window. It needs some context.
const CONTEXT: usize = WINDOW * 7;

struct Silero {
    context: WhisperVadContext,
    recent: Vec<f32>,
}
impl Silero {
    fn load() -> Result<Self> {
        let mut params = WhisperVadContextParams::new();
        params.set_n_threads(1);
        let path = path(&SPEECH)?;
        let context = WhisperVadContext::new(path.to_str().context("Model path")?, params)
            .context("Speech detection did not start")?;
        Ok(Self {
            context,
            recent: Vec::new(),
        })
    }
}
impl Detector for Silero {
    fn speech(&mut self, window: &[f32]) -> Result<f32> {
        let old = self.recent.len().saturating_sub(CONTEXT);
        self.recent.drain(..old);
        self.recent.extend_from_slice(window);
        self.context.detect_speech(&self.recent)?;
        self.context
            .probabilities()
            .last()
            .copied()
            .context("Speech detection gave no result")
    }
}

#[cfg(test)]
mod tests {
    use super::{once, words};
    #[test]
    fn descriptions_of_sounds_are_not_words() {
        assert_eq!(words(" Scroll down.\n"), "Scroll down.");
        assert_eq!(words(". Open Safari."), "Open Safari.");
        for sound in ["[BLANK_AUDIO]", " (coughs)", "♪ music ♪", " . . .", ""] {
            assert_eq!(words(sound), "");
        }
    }
    #[test]
    fn a_command_is_heard_once() {
        assert_eq!(
            once("Open Safari. Open Safari. Open Safari."),
            "Open Safari."
        );
        assert_eq!(once("Stop, stop. Stop."), "Stop, stop. Stop.");
        for text in ["Type 3.5 times...", "No. Use the other one.", "Wait"] {
            assert_eq!(once(text), text);
        }
    }
}
