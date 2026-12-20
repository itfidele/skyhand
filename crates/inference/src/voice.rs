//! Live speech recognition. Sound stays in short buffers in memory and is
//! dropped once it is recognized. Nothing here writes it to disk.
use anyhow::{Result, bail, ensure};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
mod sound;
#[cfg(feature = "voice")]
mod whisper;
#[cfg(not(feature = "voice"))]
mod whisper {
    use super::*;
    pub fn ready() -> bool {
        false
    }
    pub fn download() -> Result<()> {
        engine().map(|_| ())
    }
    pub fn download_with_progress(
        _cancel: &AtomicBool,
        _progress: impl FnMut(crate::builtin::Progress),
    ) -> Result<()> {
        download()
    }
    pub fn finish() {}
    pub fn prepare() {}
    pub fn engine() -> Result<(Box<dyn Recognizer>, Box<dyn Detector>)> {
        bail!("This build omits speech recognition")
    }
}
pub use sound::microphones;
pub use whisper::{download, download_with_progress, finish, prepare, ready};

/// Samples in a second. Engines get mono sound at this rate.
const RATE: usize = 16000;
/// Sound is judged in steps of 32 ms.
const WINDOW: usize = 512;
/// What to keep from before the first word. Words often start softly.
const BEFORE: usize = RATE * 3 / 10;
/// A longer phrase is cut here. Whisper hears at most 30 seconds at a time.
const LONGEST: usize = RATE * 28;
/// Quiet that a pass needs at its end before its last word counts as whole.
const SETTLED: usize = windows(96);
const fn windows(ms: usize) -> usize {
    (RATE * ms / 1000).div_ceil(WINDOW)
}

/// Turns speech into words. Implement this and `Detector` to use another
/// speech engine. Nothing outside this module depends on the current one.
pub trait Recognizer: Send {
    /// `hint` is example text that makes the words in it more likely.
    fn text(&mut self, samples: &[f32], hint: &str) -> Result<Words>;
}
/// What a recognizer made of some sound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    /// Empty for sound without words.
    pub text: String,
    /// False if this can be a guess. Music, for example, can sound like words.
    pub sure: bool,
}
/// Tells speech from other sound.
pub trait Detector: Send {
    /// How likely the newest `window` is speech, from 0 to 1.
    fn speech(&mut self, window: &[f32]) -> Result<f32>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Voice {
    /// The microphone is on and the engine is loaded.
    Ready,
    /// The user started to speak.
    Speech,
    /// What the user said so far. The words can still change.
    Partial(String),
    /// The user paused. With `more`, they already speak again.
    Phrase { words: Words, more: bool },
}

#[derive(Clone, Debug)]
pub struct Options {
    /// The name of a microphone. The system's choice is used if this is empty
    /// or not connected.
    pub microphone: String,
    /// From 0 to 1. A higher value also picks up quiet speech, and more noise.
    pub sensitivity: f32,
}

/// Words that voice control expects. Without them, a small model confuses
/// short commands with everyday words, such as “Copy” with “Coffee”.
const HINT: &str = "Scroll down. Click Search. Open Safari. Type hello. Go back. New tab. Press Escape. Select all. Copy. Paste. Undo. Close window. No, use the other one. Wait. Pause. Continue. Never mind. Cancel that. Guide mode. Control mode. Emergency stop. Stop listening. Stop.";

/// Keep listening until `stop` is set. `finished` tells whether more words
/// cannot change the meaning. Such a phrase ends after a shorter pause.
pub fn control(
    stop: &AtomicBool,
    options: &Options,
    finished: fn(&str) -> bool,
    hear: impl FnMut(Voice),
) -> Result<()> {
    control_stream(stop, options, finished, hear, None)
}
/// An optional nonblocking sink for explicitly authorized, resampled 16 kHz
/// mono sound. Dictation never shares this path.
pub type Stream = Option<Box<dyn FnMut(&[f32]) + Send>>;
pub fn control_stream(
    stop: &AtomicBool,
    options: &Options,
    finished: fn(&str) -> bool,
    hear: impl FnMut(Voice),
    stream: Stream,
) -> Result<()> {
    let mut live = Live::new(options.sensitivity, windows(600), finished, hear);
    live.stream = stream;
    listen(stop, options, HINT, false, live)
}

/// Listen to one phrase. It ends at a long pause, or when `stop` is set.
pub fn dictate(stop: &AtomicBool, options: &Options, mut hear: impl FnMut(Voice)) -> Result<()> {
    let mut heard = false;
    let live = Live::new(
        options.sensitivity,
        windows(1100),
        |_| false,
        |event| {
            if let Voice::Phrase { words, .. } = &event {
                heard |= !words.text.is_empty();
            }
            hear(event)
        },
    );
    listen(stop, options, "", true, live)?;
    ensure!(heard, "No words recognized");
    Ok(())
}

/// What the listening loop waits for.
enum Input {
    Sound(Vec<f32>),
    /// The result of a pass, and how long it took.
    Words(Result<Words>, Duration),
    /// The microphone was unplugged or failed.
    Lost,
}

fn listen(
    stop: &AtomicBool,
    options: &Options,
    hint: &str,
    once: bool,
    live: Live<impl FnMut(Voice)>,
) -> Result<()> {
    // Loading can take seconds the first time. Open the microphone after it,
    // so nothing said before voice control was ready runs late.
    let (recognizer, detector) = whisper::engine()?;
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let (tx, input) = mpsc::sync_channel(1024);
    let mic = sound::Microphone::open(&options.microphone, tx.clone())?;
    let engine = (recognizer, detector, hint);
    follow(stop, mic.rate, (tx, input), engine, once, live)
}

/// Pass sound to the engine and its words to `live`. Recognition has a thread
/// of its own, so speech is noticed while an earlier phrase is recognized.
fn follow(
    stop: &AtomicBool,
    rate: u32,
    (tx, input): (mpsc::SyncSender<Input>, mpsc::Receiver<Input>),
    (mut recognizer, mut detector, hint): (Box<dyn Recognizer>, Box<dyn Detector>, &str),
    once: bool,
    mut live: Live<impl FnMut(Voice)>,
) -> Result<()> {
    thread::scope(|scope| {
        // Both ends close when this closure returns, which ends the thread.
        let input = input;
        let (jobs, work) = mpsc::sync_channel::<Vec<f32>>(1);
        scope.spawn(move || {
            for samples in work {
                let start = Instant::now();
                let words = recognizer.text(&samples, hint);
                if tx.send(Input::Words(words, start.elapsed())).is_err() {
                    break;
                }
            }
        });
        let mut resampler = sound::Resampler::new(rate);
        let mut pending = Vec::new();
        let started = Instant::now();
        let mut last = started;
        let (mut ready, mut silent) = (false, true);
        loop {
            let stopping = stop.load(Ordering::Acquire);
            if stopping && (!once || live.idle()) || once && live.heard {
                return Ok(());
            }
            if stopping && live.speaking {
                // The user ended dictation by hand instead of pausing.
                live.close()?;
            }
            match input.recv_timeout(Duration::from_millis(100)) {
                Ok(Input::Sound(chunk)) if !stopping => {
                    last = Instant::now();
                    if !ready {
                        ready = true;
                        (live.hear)(Voice::Ready);
                    }
                    // Without permission, macOS delivers exact zeros instead
                    // of an error.
                    silent &= chunk.iter().all(|v| *v == 0.);
                    ensure!(
                        !silent || started.elapsed() < Duration::from_secs(20),
                        "No sound from the microphone. Check Microphone in Permissions."
                    );
                    resampler.push(&chunk, &mut pending);
                    let (whole, rest) = pending.as_chunks::<WINDOW>();
                    for window in whole {
                        if let Some(stream) = &mut live.stream
                            && !stop.load(Ordering::Acquire)
                        {
                            stream(window);
                        }
                        live.sound(window, detector.speech(window)?)?;
                    }
                    pending = rest.to_vec();
                    ensure!(
                        !once || !live.idle() || last - started < Duration::from_secs(30),
                        "No speech detected"
                    );
                }
                Ok(Input::Words(words, took)) => live.words(words?, took),
                Ok(Input::Lost) => bail!("The microphone was disconnected."),
                Ok(Input::Sound(_)) => {}
                Err(_) => ensure!(
                    last.elapsed() < Duration::from_secs(5),
                    "The microphone stopped. Check the input device and start again."
                ),
            }
            if let Some(samples) = live.next() {
                ensure!(jobs.send(samples).is_ok(), "Speech recognition stopped");
            }
        }
    })
}

/// A stretch of sound on its way to the recognizer.
struct Pass {
    phrase: u64,
    /// How much of the phrase it covers.
    len: usize,
    /// The phrase is over, and this covers all of it.
    last: bool,
}

/// Decides when a phrase starts and ends, and what to recognize next. It
/// counts sound instead of reading a clock, so a busy computer cannot split a
/// phrase. While the user speaks, the phrase so far is recognized again and
/// again. That gives live words, and often the final ones before the pause is
/// over.
struct Live<F> {
    stream: Stream,
    hear: F,
    /// How likely speech has to be.
    limit: f32,
    /// Quiet windows that end a phrase.
    pause: usize,
    finished: fn(&str) -> bool,
    /// The current phrase, or the moment before the next one.
    sound: Vec<f32>,
    speaking: bool,
    /// Windows of speech, and of quiet, up to now.
    run: usize,
    quiet: usize,
    /// Where the last speech in `sound` ends.
    end: usize,
    /// The number of the current phrase.
    phrase: u64,
    /// How much of `sound` was sent to the recognizer, and what came back.
    asked: usize,
    known: Option<(usize, Words)>,
    /// New windows between two passes.
    every: usize,
    /// The pass that the recognizer works on.
    current: Option<Pass>,
    /// Phrases that are over and still need a pass.
    closed: VecDeque<(u64, Vec<f32>)>,
    /// A phrase with words was reported.
    heard: bool,
}
impl<F: FnMut(Voice)> Live<F> {
    fn new(sensitivity: f32, pause: usize, finished: fn(&str) -> bool, hear: F) -> Self {
        Self {
            hear,
            stream: None,
            limit: (1. - sensitivity).clamp(0.2, 0.9),
            pause,
            finished,
            sound: Vec::new(),
            speaking: false,
            run: 0,
            quiet: 0,
            end: 0,
            phrase: 0,
            asked: 0,
            known: None,
            every: 0,
            current: None,
            closed: VecDeque::new(),
            heard: false,
        }
    }
    /// Nothing was said that is still to be reported.
    fn idle(&self) -> bool {
        !self.speaking && self.current.is_none() && self.closed.is_empty()
    }
    /// The length at which a pass covers everything said in this phrase.
    fn whole(&self) -> usize {
        self.end + SETTLED * WINDOW
    }
    fn sound(&mut self, window: &[f32], speech: f32) -> Result<()> {
        self.sound.extend_from_slice(window);
        // Softer sounds count once someone speaks, such as the end of a word.
        if speech > self.limit - if self.speaking { 0.15 } else { 0. } {
            self.run += 1;
            self.quiet = 0;
        } else {
            self.run = 0;
            self.quiet += 1;
        }
        if !self.speaking {
            // One window alone is a tap or a click.
            if self.run < 2 {
                let keep = BEFORE + self.run * WINDOW;
                self.sound.drain(..self.sound.len().saturating_sub(keep));
                return Ok(());
            }
            self.speaking = true;
            self.asked = self.sound.len();
            (self.hear)(Voice::Speech);
        }
        if self.quiet == 0 {
            self.end = self.sound.len();
        }
        let enough = match &self.known {
            Some((len, Words { text, sure }))
                if *len >= self.whole() && (text.is_empty() || *sure && (self.finished)(text)) =>
            {
                self.pause.min(windows(320))
            }
            _ => self.pause,
        };
        if self.quiet >= enough || self.sound.len() >= LONGEST {
            self.close()?;
        }
        Ok(())
    }
    /// End the phrase. Its words follow at once if they are known already.
    fn close(&mut self) -> Result<()> {
        let whole = self.whole();
        let phrase = self.phrase;
        let sound = std::mem::take(&mut self.sound);
        self.phrase += 1;
        self.speaking = false;
        self.run = 0;
        match (self.known.take(), &mut self.current) {
            (Some((len, words)), _) if len >= whole => self.report(words),
            (_, Some(pass)) if pass.phrase == phrase && pass.len >= whole => pass.last = true,
            _ => {
                self.closed.push_back((phrase, sound));
                // Acting on words from long ago is worse than giving up.
                ensure!(
                    self.closed.len() <= 4,
                    "This computer is too slow to follow your voice."
                );
            }
        }
        Ok(())
    }
    fn report(&mut self, words: Words) {
        self.heard |= !words.text.is_empty();
        (self.hear)(Voice::Phrase {
            words,
            more: self.speaking,
        });
    }
    /// The sound to recognize now, if the recognizer is free. Finished phrases
    /// go first and in order.
    fn next(&mut self) -> Option<Vec<f32>> {
        if self.current.is_some() {
            return None;
        }
        if let Some((phrase, sound)) = self.closed.pop_front() {
            self.current = Some(Pass {
                phrase,
                len: sound.len(),
                last: true,
            });
            return Some(sound);
        }
        let len = self.sound.len();
        let due = if self.quiet == 0 {
            len >= self.asked + self.every.max(windows(256)) * WINDOW
        } else {
            self.quiet >= SETTLED && self.asked < self.whole()
        };
        (self.speaking && due).then(|| {
            self.asked = len;
            self.current = Some(Pass {
                phrase: self.phrase,
                len,
                last: false,
            });
            self.sound.clone()
        })
    }
    /// The words of the pass that `next` started.
    fn words(&mut self, words: Words, took: Duration) {
        let Some(pass) = self.current.take() else {
            return;
        };
        // Leave a slow computer half of its time, also for the last pass.
        self.every = windows(took.as_millis() as usize * 2);
        if pass.last {
            self.report(words);
        } else if pass.phrase == self.phrase {
            let old = self.known.as_ref().map_or("", |(_, old)| &old.text);
            if !words.text.is_empty() && words.text != old {
                (self.hear)(Voice::Partial(words.text.clone()));
            }
            self.known = Some((pass.len, words));
        }
    }
}

#[cfg(test)]
mod tests;
