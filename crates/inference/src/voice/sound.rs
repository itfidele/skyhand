//! The microphone, and its sound at the rate that speech engines expect.
use super::{Input, RATE};
use anyhow::{Context, Result, bail};
use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{f64::consts::PI, sync::mpsc::SyncSender};

/// The names of the connected microphones.
pub fn microphones() -> Vec<String> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };
    let mut names: Vec<_> = devices.filter_map(|d| d.name().ok()).collect();
    names.sort();
    names.dedup();
    names
}

pub(super) struct Microphone {
    _stream: cpal::Stream,
    pub rate: u32,
}
impl Microphone {
    pub fn open(name: &str, tx: SyncSender<Input>) -> Result<Self> {
        let host = cpal::default_host();
        let chosen = || {
            let mut devices = host.input_devices().ok()?;
            devices.find(|d| d.name().is_ok_and(|n| n == name))
        };
        let device = (!name.is_empty())
            .then(chosen)
            .flatten()
            .or_else(|| host.default_input_device())
            .context("No microphone is connected")?;
        let config = device.default_input_config()?;
        let cfg = config.config();
        let stream = match config.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, &cfg, tx)?,
            SampleFormat::I16 => stream::<i16>(&device, &cfg, tx)?,
            SampleFormat::I32 => stream::<i32>(&device, &cfg, tx)?,
            SampleFormat::U16 => stream::<u16>(&device, &cfg, tx)?,
            _ => bail!("Unsupported microphone format"),
        };
        stream.play()?;
        Ok(Self {
            _stream: stream,
            rate: cfg.sample_rate.0,
        })
    }
}
fn stream<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    tx: SyncSender<Input>,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(cfg.channels);
    let lost = tx.clone();
    Ok(device.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let mono = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame.iter().map(|v| v.to_sample::<f32>()).sum::<f32>() / channels as f32
                })
                .collect();
            let _ = tx.try_send(Input::Sound(mono));
        },
        move |error| {
            if matches!(error, cpal::StreamError::DeviceNotAvailable) {
                let _ = lost.try_send(Input::Lost);
            }
        },
        None,
    )?)
}

/// Positions between two samples that have a filter of their own.
const STEPS: usize = 256;

/// Converts sound to 16 kHz as it arrives. It removes tones that the lower
/// rate cannot carry. They would otherwise return as noise in the speech.
pub(super) struct Resampler {
    /// Input samples for each output sample.
    step: f64,
    /// The input that later output still needs, and where that output starts.
    tail: Vec<f32>,
    at: f64,
    /// Input samples on each side of an output sample.
    half: usize,
    filters: Vec<Vec<f32>>,
}
impl Resampler {
    pub fn new(rate: u32) -> Self {
        let step = f64::from(rate) / RATE as f64;
        let cut = 0.92 / step.max(1.);
        let half = (16. / cut).ceil() as usize;
        let filter = |i: usize| {
            let part = i as f64 / STEPS as f64;
            let taps: Vec<_> = (0..half * 2)
                .map(|k| {
                    let t = k as f64 - (half - 1) as f64 - part;
                    let x = PI * cut * t;
                    let sinc = if x.abs() < 1e-9 { 1. } else { x.sin() / x };
                    sinc * (0.5 + 0.5 * (PI * t / half as f64).cos())
                })
                .collect();
            let sum: f64 = taps.iter().sum();
            taps.into_iter().map(|v| (v / sum) as f32).collect()
        };
        Self {
            step,
            tail: vec![0.; half - 1],
            at: (half - 1) as f64,
            half,
            filters: (0..=STEPS).map(filter).collect(),
        }
    }
    pub fn push(&mut self, chunk: &[f32], out: &mut Vec<f32>) {
        if self.step == 1. {
            return out.extend_from_slice(chunk);
        }
        self.tail.extend_from_slice(chunk);
        while self.at as usize + self.half < self.tail.len() {
            let i = self.at as usize;
            let filter = &self.filters[(self.at.fract() * STEPS as f64).round() as usize];
            let around = &self.tail[i + 1 - self.half..];
            out.push(around.iter().zip(filter).map(|(a, b)| a * b).sum());
            self.at += self.step;
        }
        let done = (self.at as usize + 1 - self.half).min(self.tail.len());
        self.tail.drain(..done);
        self.at -= done as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The level of a tone after conversion, fed in uneven pieces.
    fn level(rate: u32, tone: f64) -> (usize, f32) {
        let sound: Vec<f32> = (0..rate)
            .map(|i| (f64::from(i) * tone * 2. * PI / f64::from(rate)).sin() as f32)
            .collect();
        let (mut resampler, mut out) = (Resampler::new(rate), Vec::new());
        for chunk in sound.chunks(331) {
            resampler.push(chunk, &mut out);
        }
        let middle = &out[2000..14000];
        let power = middle.iter().map(|v| v * v).sum::<f32>() / middle.len() as f32;
        (out.len(), power.sqrt())
    }
    #[test]
    fn speech_passes_and_higher_tones_do_not() {
        for rate in [8000, 24000, 44100, 48000, 96000] {
            let (len, speech) = level(rate, 1000.);
            assert!((15950..=16000).contains(&len), "{rate} gave {len}");
            assert!((speech - 0.707).abs() < 0.01, "{rate} gave {speech}");
        }
        for rate in [44100, 48000, 96000] {
            let (_, hiss) = level(rate, 11000.);
            assert!(hiss < 0.002, "{rate} gave {hiss}");
        }
        assert_eq!(level(16000, 1000.).0, 16000);
    }
}
