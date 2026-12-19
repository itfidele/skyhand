//! Local Kokoro inference. C layout follows sherpa-onnx v1.12.14 c-api.h,
//! lines 926–988. Never pass these structures to other versions.
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

type Str = *const c_char;
type Engine = *const c_void;

#[repr(C)]
#[derive(Default)]
struct Vits {
    paths: [Str; 4],
    scales: [f32; 3],
    dict: Str,
}
#[repr(C)]
#[derive(Default)]
struct Matcha {
    paths: [Str; 5],
    scales: [f32; 2],
    dict: Str,
}
#[repr(C)]
#[derive(Default)]
struct Kokoro {
    model: Str,
    voices: Str,
    tokens: Str,
    data: Str,
    length_scale: f32,
    dict: Str,
    lexicon: Str,
    lang: Str,
}
#[repr(C)]
#[derive(Default)]
struct Kitten {
    paths: [Str; 4],
    length_scale: f32,
}
#[repr(C)]
#[derive(Default)]
struct Models {
    vits: Vits,
    threads: i32,
    debug: i32,
    provider: Str,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
}
#[repr(C)]
#[derive(Default)]
struct Config {
    models: Models,
    fsts: Str,
    max_sentences: i32,
    fars: Str,
    silence: f32,
}
#[repr(C)]
struct Wave {
    samples: *const f32,
    n: i32,
    rate: i32,
}

fn synthesize(dir: &Path, text: &str) -> Result<(Vec<f32>, u32)> {
    let text = CString::new(text.trim())?;
    let path = |name: &str| -> Result<CString> {
        let p = dir.join(name);
        ensure!(
            p.exists(),
            "Missing Kokoro file {}. See TTS.md.",
            p.display()
        );
        Ok(CString::new(
            p.to_str().context("Unsupported model directory")?,
        )?)
    };
    let model = path("model.onnx")?;
    let voices = path("voices.bin")?;
    let tokens = path("tokens.txt")?;
    let data = path("espeak-ng-data")?;
    let config = Config {
        models: Models {
            threads: 2,
            provider: c"cpu".as_ptr(),
            kokoro: Kokoro {
                model: model.as_ptr(),
                voices: voices.as_ptr(),
                tokens: tokens.as_ptr(),
                data: data.as_ptr(),
                length_scale: 1.,
                ..Default::default()
            },
            ..Default::default()
        },
        max_sentences: 1,
        silence: 1.,
        ..Default::default()
    };
    let library = dir
        .join(libloading::library_filename("sherpa-onnx-c-api"))
        .canonicalize()
        .context("Install sherpa-onnx v1.12.14 beside Kokoro. See TTS.md.")?;
    // SAFETY: The user installs a trusted native runtime. Verify its version
    // before crossing the version-specific ABI. Resolve every destructor before
    // allocating. Config strings and the library outlive inference and cleanup.
    unsafe {
        let lib = libloading::Library::new(library)?;
        let version = lib.get::<unsafe extern "C" fn() -> Str>(b"SherpaOnnxGetVersionStr")?();
        ensure!(
            !version.is_null()
                && matches!(CStr::from_ptr(version).to_bytes(), b"1.12.14" | b"v1.12.14"),
            "Kokoro needs sherpa-onnx v1.12.14"
        );
        let create = lib
            .get::<unsafe extern "C" fn(*const Config) -> Engine>(b"SherpaOnnxCreateOfflineTts")?;
        let generate = lib.get::<unsafe extern "C" fn(Engine, Str, i32, f32) -> *const Wave>(
            b"SherpaOnnxOfflineTtsGenerate",
        )?;
        let destroy = lib.get::<unsafe extern "C" fn(Engine)>(b"SherpaOnnxDestroyOfflineTts")?;
        let free = lib.get::<unsafe extern "C" fn(*const Wave)>(
            b"SherpaOnnxDestroyOfflineTtsGeneratedAudio",
        )?;
        let engine = create(&config);
        ensure!(!engine.is_null(), "Kokoro initialization failed");
        let audio = generate(engine, text.as_ptr(), 0, 1.);
        let result = audio.as_ref().and_then(|w| {
            if w.samples.is_null()
                || !(8_000..=96_000).contains(&w.rate)
                || w.n <= 0
                || w.n > w.rate * 600
            {
                return None;
            }
            Some((
                std::slice::from_raw_parts(w.samples, w.n as usize).to_vec(),
                w.rate as u32,
            ))
        });
        if !audio.is_null() {
            free(audio);
        }
        destroy(engine);
        result.context("Kokoro returned no playable audio")
    }
}

struct Playback {
    samples: Vec<f32>,
    position: f64,
    step: f64,
}
impl Playback {
    fn frame(&mut self) -> Option<f32> {
        let index = self.position as usize;
        let start = *self.samples.get(index)?;
        let end = self.samples.get(index + 1).copied().unwrap_or(start);
        let sample = start + (end - start) * self.position.fract() as f32;
        self.position += self.step;
        Some(sample.clamp(-1., 1.))
    }
}

fn play<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mono: Vec<f32>,
    rate: u32,
    stop: impl Fn() -> bool,
) -> Result<()>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let timeout = Duration::from_secs_f64(mono.len() as f64 / rate as f64 + 5.);
    let mut playback = Playback {
        samples: mono,
        position: 0.,
        step: rate as f64 / cfg.sample_rate.0 as f64,
    };
    let channels = usize::from(cfg.channels);
    let (sender, receiver) = mpsc::sync_channel(1);
    let err = sender.clone();
    let mut silence = 0;
    let cfg_rate_tail = cfg.sample_rate.0 / 6;
    let stream = device.build_output_stream(
        cfg,
        move |data: &mut [T], _| {
            for frame in data.chunks_exact_mut(channels) {
                let sample = playback.frame().unwrap_or_else(|| {
                    silence += 1;
                    0.
                });
                frame.fill(T::from_sample(sample));
            }
            // Drain the last hardware buffer before dropping the stream.
            if silence >= cfg_rate_tail {
                let _ = sender.try_send(true);
            }
        },
        move |_| {
            let _ = err.try_send(false);
        },
        None,
    )?;
    stream.play()?;
    let end = Instant::now() + timeout;
    while !stop() {
        match receiver.recv_timeout(Duration::from_millis(30)) {
            Ok(finished) => {
                ensure!(finished, "Audio device disconnected");
                break;
            }
            Err(_) => ensure!(Instant::now() < end, "Audio output stalled"),
        }
    }
    Ok(())
}

/// Read `text` aloud until it ends or `stop` returns true.
pub fn speak(text: &str, stop: impl Fn() -> bool) -> Result<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let root = skyhand_core::store::home()?.join("kokoro");
    let device = cpal::default_host()
        .default_output_device()
        .context("No speaker available")?;
    let output = device.default_output_config()?;
    let cfg = output.config();
    ensure!(
        cfg.channels > 0 && cfg.sample_rate.0 > 0,
        "Invalid speaker configuration"
    );
    let (samples, rate) = synthesize(&root, text)?;
    match output.sample_format() {
        SampleFormat::F32 => play::<f32>(&device, &cfg, samples, rate, stop),
        SampleFormat::I16 => play::<i16>(&device, &cfg, samples, rate, stop),
        SampleFormat::U16 => play::<u16>(&device, &cfg, samples, rate, stop),
        SampleFormat::I32 => play::<i32>(&device, &cfg, samples, rate, stop),
        _ => bail!("Unsupported speaker format"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interpolation_drains_at_native_length() {
        let mut audio = Playback {
            samples: vec![-1., 1.],
            position: 0.,
            step: 0.5,
        };
        let output: Vec<_> = std::iter::from_fn(|| audio.frame()).collect();
        assert_eq!(output, vec![-1., 0., 1., 1.]);
    }
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn runtime_layout_matches_pinned_header() {
        assert_eq!(std::mem::offset_of!(Models, kokoro), 128);
        assert_eq!(std::mem::size_of::<Config>(), 264);
        assert_eq!(std::mem::size_of::<Wave>(), 16);
    }
}
