//! Device rate to the recognizer's 16 kHz, with a proper anti-aliasing filter.

use anyhow::{Result, anyhow};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

const RATE: usize = tinyasr::SAMPLE_RATE as usize;

/// Streaming mono resampler. Works in 20 ms chunks and delays the audio by half of one.
pub struct MonoResampler {
    /// None: the input already has the right rate.
    fft: Option<Fft<f32>>,
    pending: Vec<f32>,
    chunk: Vec<f32>,
}

impl MonoResampler {
    pub fn new(input_rate: u32) -> Result<Self> {
        let rate = input_rate as usize;
        let fft = (rate != RATE)
            .then(|| Fft::new(rate, RATE, (rate / 50).max(1), 1, FixedSync::Both))
            .transpose()
            .map_err(|e| anyhow!("cannot resample from {input_rate} Hz: {e}"))?;
        let chunk = vec![0.0; fft.as_ref().map_or(0, |f| f.output_frames_max())];
        Ok(Self {
            fft,
            pending: Vec::new(),
            chunk,
        })
    }

    /// Appends what `input` completes to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        let Some(fft) = &mut self.fft else {
            out.extend_from_slice(input);
            return Ok(());
        };
        self.pending.extend_from_slice(input);
        let mut used = 0;
        loop {
            let need = fft.input_frames_next();
            let Some(input) = self.pending.get(used..used + need) else {
                break;
            };
            let frames = self.chunk.len();
            let input = InterleavedSlice::new(input, 1, need)?;
            let mut output = InterleavedSlice::new_mut(&mut self.chunk, 1, frames)?;
            let (_, written) = fft.process_into_buffer(&input, &mut output, None)?;
            out.extend_from_slice(&self.chunk[..written]);
            used += need;
        }
        self.pending.drain(..used);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// One second of a tone at `rate`, resampled in uneven pieces.
    fn resampled_tone(rate: u32, hz: f32) -> Vec<f32> {
        let tone: Vec<f32> = (0..rate)
            .map(|i| (i as f32 * hz / rate as f32 * TAU).sin())
            .collect();
        let mut resampler = MonoResampler::new(rate).unwrap();
        let mut out = Vec::new();
        for piece in tone.chunks(333) {
            resampler.process(piece, &mut out).unwrap();
        }
        out
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn keeps_speech_and_length() {
        for rate in [8000, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000] {
            let out = resampled_tone(rate, 1000.0);
            assert!(
                (15_300..=16_000).contains(&out.len()),
                "{rate}: {}",
                out.len()
            );
            let level = rms(&out[2000..14_000]);
            assert!((level - 0.5f32.sqrt()).abs() < 0.01, "{rate}: {level}");
            // Still 1 kHz: one rising zero crossing per 16 samples.
            let crossings = out[2000..14_000]
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            assert!((749..=751).contains(&crossings), "{rate}: {crossings}");
        }
    }

    #[test]
    fn removes_what_would_alias() {
        for rate in [44_100, 48_000] {
            let level = rms(&resampled_tone(rate, 11_000.0)[2000..14_000]);
            assert!(level < 0.001, "{rate}: {level}");
        }
    }

    #[test]
    fn same_rate_passes_through() {
        let mut out = Vec::new();
        MonoResampler::new(16_000)
            .unwrap()
            .process(&[0.1, 0.2], &mut out)
            .unwrap();
        assert_eq!(out, [0.1, 0.2]);
    }
}
