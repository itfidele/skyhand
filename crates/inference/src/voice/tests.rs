use super::*;

/// Says what it heard by the level of the sound: each speech window has the
/// level of its word.
const SAID: [&str; 4] = ["", "Scroll", "down", "Stop"];
fn said(samples: &[f32]) -> String {
    let mut words: Vec<_> = samples
        .chunks(WINDOW)
        .map(|w| SAID[(w[w.len() / 2] * 10.).round() as usize])
        .collect();
    words.dedup();
    words.retain(|w| !w.is_empty());
    words.join(" ")
}
fn sure(text: &str) -> Words {
    Words {
        text: text.into(),
        sure: true,
    }
}
struct Levels;
impl Recognizer for Levels {
    fn text(&mut self, samples: &[f32], _: &str) -> Result<Words> {
        Ok(sure(&said(samples)))
    }
}
struct Level;
impl Detector for Level {
    fn speech(&mut self, window: &[f32]) -> Result<f32> {
        Ok(if window[WINDOW / 2] > 0.05 { 0.9 } else { 0.1 })
    }
}
fn phrase(text: &str, more: bool) -> Voice {
    Voice::Phrase {
        words: sure(text),
        more,
    }
}
fn partial(text: &str) -> Voice {
    Voice::Partial(text.into())
}

/// Play words and pauses, given in ms. Each pass takes `delay` windows.
/// Returns every event with the time it came at.
fn play(parts: &[(usize, usize)], delay: usize) -> Vec<(usize, Voice)> {
    let now = std::cell::Cell::new(0);
    let mut heard = Vec::new();
    let finished = |text: &str| text == "Stop";
    let mut live = Live::new(0.5, windows(600), finished, |event| {
        heard.push((now.get() * 32, event))
    });
    let mut work: Option<(usize, String)> = None;
    for (word, ms) in parts {
        for _ in 0..ms / 32 {
            now.set(now.get() + 1);
            let window = [*word as f32 / 10.; WINDOW];
            let speech = Level.speech(&window).unwrap();
            live.sound(&window, speech).unwrap();
            if let Some((due, _)) = work
                && due <= now.get()
            {
                live.words(sure(&work.take().unwrap().1), Duration::ZERO);
            }
            if let Some(samples) = live.next() {
                work = Some((now.get() + delay, said(&samples)));
            }
        }
    }
    drop(live);
    heard
}
fn events(parts: &[(usize, usize)], delay: usize) -> Vec<Voice> {
    play(parts, delay).into_iter().map(|(_, e)| e).collect()
}

#[test]
fn words_appear_while_the_user_speaks() {
    let parts = [(0, 992), (1, 480), (0, 160), (2, 480), (0, 1600)];
    let heard = play(&parts, 2);
    let expected = [
        Voice::Speech,
        partial("Scroll"),
        partial("Scroll down"),
        phrase("Scroll down", false),
    ];
    assert!(heard.iter().map(|(_, e)| e).eq(&expected), "{heard:?}");
    // Speech is noticed at once, and the phrase ends soon after the pause.
    assert!(heard[0].0 <= 992 + 64, "{heard:?}");
    assert!(heard[3].0 - 2112 <= 640, "{heard:?}");
    // The short gap between the words did not split them.
}
#[test]
fn a_finished_command_needs_a_shorter_pause() {
    let heard = play(&[(0, 320), (3, 320), (0, 1600)], 2);
    let (at, last) = heard.last().unwrap();
    assert_eq!(*last, phrase("Stop", false));
    assert!(at - 640 <= 384, "{heard:?}");
    // The word may still be growing while the user speaks on.
    let heard = events(&[(0, 320), (3, 320), (0, 160), (1, 320), (0, 1600)], 2);
    assert_eq!(heard.last(), Some(&phrase("Stop Scroll", false)));
}
#[test]
fn taps_and_silence_are_not_speech() {
    assert!(events(&[(0, 3200)], 1).is_empty());
    assert!(events(&[(0, 320), (1, 32), (0, 1600), (2, 32), (0, 640)], 1).is_empty());
}
#[test]
fn a_slow_recognizer_loses_nothing_and_keeps_the_order() {
    let parts = [
        (0, 320),
        (1, 480),
        (0, 640),
        (2, 480),
        (0, 640),
        (3, 480),
        (0, 4800),
    ];
    let phrases: Vec<_> = events(&parts, 24)
        .into_iter()
        .filter(|e| matches!(e, Voice::Phrase { .. }))
        .collect();
    let expected = [
        phrase("Scroll", true),
        phrase("down", true),
        phrase("Stop", false),
    ];
    assert_eq!(phrases, expected);
}
#[test]
fn a_recognizer_that_cannot_keep_up_is_an_error() {
    let mut live = Live::new(0.5, windows(600), |_| false, |_| {});
    let mut result = Ok(());
    // Nobody ever answers.
    for i in 0..400 {
        let word = if i % 40 < 15 { 0.1 } else { 0. };
        let window = [word; WINDOW];
        result = result.and_then(|_| live.sound(&window, word * 9.));
        live.next();
    }
    let error = result.unwrap_err().to_string();
    assert!(error.contains("too slow"), "{error}");
}
#[test]
fn a_long_speech_is_cut_before_the_engine_would_lose_it() {
    let mut lengths = Vec::new();
    let mut live = Live::new(0.5, windows(600), |_| false, |_| {});
    for _ in 0..windows(60_000) {
        live.sound(&[0.1; WINDOW], 0.9).unwrap();
        if let Some(samples) = live.next() {
            lengths.push(samples.len());
            live.words(sure("Scroll"), Duration::ZERO);
        }
    }
    assert!(lengths.iter().all(|n| *n <= LONGEST));
    assert_eq!(live.phrase, 2);
}

/// Run the real loop with threads on sound that arrives at once.
fn run(
    parts: &[(usize, usize)],
    once: bool,
    stop: &AtomicBool,
    mut hear: impl FnMut(Voice),
) -> Result<()> {
    let (tx, input) = mpsc::sync_channel(4096);
    for (word, ms) in parts {
        // Uneven pieces, as a microphone delivers them.
        for piece in vec![*word as f32 / 10.; ms / 32 * WINDOW].chunks(700) {
            tx.send(Input::Sound(piece.to_vec())).unwrap();
        }
    }
    let live = Live::new(0.5, windows(600), |_| false, &mut hear);
    let engine: (Box<dyn Recognizer>, Box<dyn Detector>, _) =
        (Box::new(Levels), Box::new(Level), "");
    follow(stop, RATE as u32, (tx, input), engine, once, live)
}
#[test]
fn listening_reports_until_it_is_stopped() {
    let stop = AtomicBool::new(false);
    let mut heard = Vec::new();
    let parts = [(0, 320), (1, 640), (0, 1600), (2, 640), (0, 1600)];
    run(&parts, false, &stop, |event| {
        if let Voice::Phrase { words, .. } = &event {
            heard.push(words.text.clone());
            stop.store(heard.len() == 2, Ordering::Release);
        }
    })
    .unwrap();
    assert_eq!(heard, ["Scroll", "down"]);
}
#[test]
fn dictation_ends_with_the_phrase_or_by_hand() {
    let mut heard = String::new();
    let mut hear = |event| {
        if let Voice::Phrase { words, .. } = event {
            heard = words.text;
        }
    };
    let stop = AtomicBool::new(false);
    // Without words, dictation waits for the next sound.
    run(&[(1, 640), (0, 1600), (2, 640)], true, &stop, &mut hear).unwrap();
    assert_eq!(heard, "Scroll");
    // The user presses the button while still speaking.
    let mut last = String::new();
    run(&[(0, 320), (2, 960)], true, &stop, |event| match event {
        Voice::Speech => stop.store(true, Ordering::Release),
        Voice::Phrase { words, .. } => last = words.text,
        _ => {}
    })
    .unwrap();
    assert_eq!(last, "down");
}
#[test]
fn a_lost_microphone_is_reported() {
    let (tx, input) = mpsc::sync_channel(4);
    tx.send(Input::Sound(vec![0.; 100])).unwrap();
    tx.send(Input::Lost).unwrap();
    let engine: (Box<dyn Recognizer>, Box<dyn Detector>, _) =
        (Box::new(Levels), Box::new(Level), "");
    let mut heard = Vec::new();
    let live = Live::new(0.5, 10, |_| false, |event| heard.push(event));
    let stop = AtomicBool::new(false);
    let result = follow(&stop, RATE as u32, (tx, input), engine, false, live);
    assert!(result.unwrap_err().to_string().contains("disconnected"));
    assert_eq!(heard, [Voice::Ready]);
}

/// Exercise the real recognizer and detector across several requests in one
/// listening loop. Only the audio source is replaced. Never open the mic or
/// dispatch a command, even if recognition is wrong.
#[cfg(all(target_os = "macos", feature = "voice"))]
#[test]
#[ignore = "Requires installed speech models and the macOS Samantha voice"]
fn macos_consecutive_voice_requests() -> Result<()> {
    let phrases = [
        "Open Calculator",
        "Switch to Safari",
        "Scroll down",
        "Emergency stop",
    ];
    let dir = tempfile::tempdir()?;
    let (tx, input) = mpsc::sync_channel(1024);
    for (i, phrase) in phrases.iter().enumerate() {
        let path = dir.path().join(format!("{i}.wav"));
        let status = std::process::Command::new("/usr/bin/say")
            .args(["-v", "Samantha", "-r", "165", "-o"])
            .arg(&path)
            .args(["--file-format=WAVE", "--data-format=LEI16@16000"])
            .arg(format!("{phrase}."))
            .status()?;
        ensure!(status.success(), "Failed to synthesize {phrase}");
        let wav = std::fs::read(path)?;
        // macOS inserts a variable-length padding chunk before the PCM.
        let start = wav.windows(4).position(|w| w == b"data").expect("WAV data");
        let len = u32::from_le_bytes(wav[start + 4..start + 8].try_into()?) as usize;
        let pcm = &wav[start + 8..][..len];
        let mut audio = vec![0.; RATE / 2];
        audio.extend(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .map(|s| i16::from_le_bytes(*s) as f32 / 32768.),
        );
        audio.resize(audio.len() + RATE, 0.);
        for chunk in audio.chunks(1024) {
            tx.try_send(Input::Sound(chunk.to_vec()))
                .expect("sample queue");
        }
    }
    let (recognizer, detector) = whisper::engine()?;
    let stop = AtomicBool::new(false);
    let mut heard = Vec::new();
    let live = Live::new(
        0.5,
        windows(600),
        |_| false,
        |event| {
            if let Voice::Phrase { words, .. } = event {
                assert!(words.sure, "Uncertain recognition of {:?}", words.text);
                heard.push(words.text.trim_end_matches(['.', '!']).to_ascii_lowercase());
                stop.store(heard.len() == phrases.len(), Ordering::Release);
            }
        },
    );
    follow(
        &stop,
        RATE as u32,
        (tx, input),
        (recognizer, detector, HINT),
        false,
        live,
    )?;
    assert_eq!(heard, phrases.map(str::to_ascii_lowercase));
    Ok(())
}
