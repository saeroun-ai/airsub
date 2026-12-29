//! Microphone capture: mono `f32` blocks at the device's own rate, handed over without ever blocking the audio callback.

mod resample;

pub use resample::MonoResampler;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, SupportedBufferSize,
};
use crossbeam_channel::{Receiver, Sender, bounded};

use crate::config::AudioConfig;

/// Blocks in circulation: about 5 s of audio, which the recognizer may fall behind before audio is lost.
const BLOCKS: usize = 256;
const BLOCKS_PER_SECOND: u32 = 50;

/// An open input device. Dropping it stops the capture.
pub struct Capture {
    _stream: cpal::Stream,
    pub name: String,
    pub rate: u32,
    /// Filled blocks, oldest first. Give them back with [`recycle`](Self::recycle).
    pub blocks: Receiver<Vec<f32>>,
    /// The stream broke and has to be opened again.
    pub failures: Receiver<String>,
    free: Sender<Vec<f32>>,
    lost: Arc<AtomicU64>,
}

impl Capture {
    pub fn open(config: &AudioConfig) -> Result<Self> {
        let device = find_device(&config.device)?;
        let name = device.to_string();
        let supported = device.default_input_config().with_context(|| {
            format!(
                "cannot use input device {name:?}; pick another one from `airsub --list-devices`"
            )
        })?;
        let mut stream_config = supported.config();
        if let SupportedBufferSize::Range { min, max } = *supported.buffer_size()
            && min <= max
        {
            let wanted = stream_config.sample_rate / BLOCKS_PER_SECOND;
            stream_config.buffer_size = BufferSize::Fixed(wanted.clamp(min, max));
        }
        let format = supported.sample_format();
        let (capture_rate, channels) = (stream_config.sample_rate, stream_config.channels);
        let open = |stream_config| -> Result<Self> {
            let (sink, blocks, free) = BlockSink::new(capture_rate, channels);
            let lost = sink.lost.clone();
            let (failed, failures) = bounded(1);
            let stream = build_stream(&device, stream_config, format, sink, failed)?;
            stream.play()?;
            Ok(Self {
                _stream: stream,
                name: name.clone(),
                rate: capture_rate,
                blocks,
                failures,
                free,
                lost,
            })
        };
        // Some devices advertise a buffer range and then refuse a size inside it.
        open(stream_config)
            .or_else(|e| {
                log::debug!("low-latency buffer refused ({e:#}), using the default size");
                stream_config.buffer_size = BufferSize::Default;
                open(stream_config)
            })
            .with_context(|| {
                format!(
                    "cannot open microphone {name:?}; check that it is connected, not used exclusively by another \
                     application, and that the system's privacy settings allow microphone access"
                )
            })
    }

    pub fn recycle(&self, mut block: Vec<f32>) {
        block.clear();
        let _ = self.free.try_send(block);
    }

    /// Samples lost since the last call because nobody took the blocks in time.
    pub fn take_lost(&self) -> u64 {
        self.lost.swap(0, Ordering::Relaxed)
    }
}

/// Lines describing the input devices, for `--list-devices`.
pub fn list_devices() -> Result<Vec<String>> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.id().ok());
    let lines = host
        .input_devices()
        .context("cannot list input devices")?
        .filter_map(|d| {
            let id = d.id().ok()?;
            let mark = if Some(&id) == default.as_ref() {
                "*"
            } else {
                " "
            };
            Some(format!("{mark} {d}\n    id: {id}"))
        })
        .collect();
    Ok(lines)
}

fn find_device(wanted: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return host.default_input_device().context(
            "no default microphone: connect one, or set audio.device to a name from `airsub --list-devices`",
        );
    }
    let mut devices: Vec<_> = host
        .input_devices()
        .context("cannot list input devices")?
        .collect();
    let names: Vec<_> = devices
        .iter()
        .map(|d| {
            (
                d.id().map_or(String::new(), |id| id.to_string()),
                d.to_string(),
            )
        })
        .collect();
    match match_device(&names, wanted) {
        Some(i) => Ok(devices.swap_remove(i)),
        None => {
            bail!("no input device matches audio.device = {wanted:?}; see `airsub --list-devices`")
        }
    }
}

/// The best match among `(id, name)` pairs: the same id, the same name, then a part of the name.
fn match_device(names: &[(String, String)], wanted: &str) -> Option<usize> {
    let lower = wanted.to_lowercase();
    names
        .iter()
        .position(|(id, _)| id == wanted)
        .or_else(|| names.iter().position(|(_, n)| n == wanted))
        .or_else(|| {
            names
                .iter()
                .position(|(_, n)| n.to_lowercase().contains(&lower))
        })
}

fn build_stream(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: SampleFormat,
    sink: BlockSink,
    failed: Sender<String>,
) -> Result<cpal::Stream> {
    fn build<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        mut sink: BlockSink,
        failed: Sender<String>,
    ) -> Result<cpal::Stream>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let on_error = move |e: cpal::Error| match e.kind() {
            ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {
                log::debug!("audio: {e}");
            }
            _ => {
                let _ = failed.try_send(e.to_string());
            }
        };
        device
            .build_input_stream(
                config,
                move |data: &[T], _: &_| sink.write(data),
                on_error,
                None,
            )
            .map_err(|e| anyhow!(e))
    }
    match format {
        SampleFormat::I8 => build::<i8>(device, config, sink, failed),
        SampleFormat::I16 => build::<i16>(device, config, sink, failed),
        SampleFormat::I24 => build::<cpal::I24>(device, config, sink, failed),
        SampleFormat::I32 => build::<i32>(device, config, sink, failed),
        SampleFormat::I64 => build::<i64>(device, config, sink, failed),
        SampleFormat::U8 => build::<u8>(device, config, sink, failed),
        SampleFormat::U16 => build::<u16>(device, config, sink, failed),
        SampleFormat::U24 => build::<cpal::U24>(device, config, sink, failed),
        SampleFormat::U32 => build::<u32>(device, config, sink, failed),
        SampleFormat::U64 => build::<u64>(device, config, sink, failed),
        SampleFormat::F32 => build::<f32>(device, config, sink, failed),
        SampleFormat::F64 => build::<f64>(device, config, sink, failed),
        other => bail!("unsupported sample format {other}"),
    }
}

/// The audio callback's end: mixes to mono into preallocated blocks. Never waits and never allocates; without a free
/// block the audio is counted as lost.
struct BlockSink {
    channels: usize,
    block_len: usize,
    current: Option<Vec<f32>>,
    free: Receiver<Vec<f32>>,
    filled: Sender<Vec<f32>>,
    lost: Arc<AtomicU64>,
}

impl BlockSink {
    /// The sink, the filled blocks and where to return them.
    fn new(rate: u32, channels: u16) -> (Self, Receiver<Vec<f32>>, Sender<Vec<f32>>) {
        let block_len = (rate / BLOCKS_PER_SECOND).max(1) as usize;
        let (free_tx, free) = bounded(BLOCKS);
        let (filled, blocks) = bounded(BLOCKS);
        for _ in 0..BLOCKS {
            let _ = free_tx.try_send(Vec::with_capacity(block_len));
        }
        let sink = Self {
            channels: usize::from(channels).max(1),
            block_len,
            current: None,
            free,
            filled,
            lost: Arc::default(),
        };
        (sink, blocks, free_tx)
    }

    fn write<T>(&mut self, data: &[T])
    where
        T: Sample,
        f32: FromSample<T>,
    {
        let gain = 1.0 / self.channels as f32;
        for frame in data.chunks_exact(self.channels) {
            if self.current.is_none() {
                self.current = self.free.try_recv().ok();
            }
            let Some(block) = &mut self.current else {
                self.lost.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            let sum: f32 = frame.iter().map(|&s| f32::from_sample(s)).sum();
            block.push(sum * gain);
            if block.len() == self.block_len
                && let Some(block) = self.current.take()
            {
                let _ = self.filled.try_send(block);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_to_mono_in_whole_blocks() {
        let (mut sink, blocks, _free) = BlockSink::new(200, 2); // 4 samples per block
        sink.write(&[16384i16, 0, -16384, -16384, 0, 0]);
        assert!(blocks.is_empty());
        sink.write(&[32767i16, 32767, 8192, 8192]);
        let block = blocks.try_recv().unwrap();
        assert_eq!(block[..3], [0.25, -0.5, 0.0]);
        assert!((block[3] - 1.0).abs() < 1e-3);
        assert!(blocks.is_empty());
    }

    #[test]
    fn unsigned_silence_is_zero() {
        let (mut sink, blocks, _free) = BlockSink::new(50, 1);
        sink.write(&[32768u16]);
        assert_eq!(blocks.try_recv().unwrap(), [0.0]);
    }

    #[test]
    fn overflow_is_counted_and_never_blocks_or_grows() {
        let (mut sink, blocks, free) = BlockSink::new(100, 1); // 2 samples per block
        let extra = 10;
        sink.write(&vec![0.5f32; 2 * BLOCKS + extra]);
        assert_eq!(blocks.len(), BLOCKS);
        assert_eq!(sink.lost.load(Ordering::Relaxed), extra as u64);
        // Capture goes on as soon as a block comes back.
        let mut block = blocks.recv().unwrap();
        assert_eq!(block.capacity(), 2);
        block.clear();
        free.try_send(block).unwrap();
        sink.write(&[0.25f32, 0.25]);
        assert_eq!(blocks.iter().take(BLOCKS).last().unwrap(), [0.25, 0.25]);
    }

    #[test]
    fn device_matching_prefers_exact() {
        let names = [
            ("alsa:hw:1", "USB Microphone Pro"),
            ("alsa:hw:2", "USB Microphone"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(match_device(&names, "alsa:hw:2"), Some(1));
        assert_eq!(match_device(&names, "USB Microphone"), Some(1));
        assert_eq!(match_device(&names, "usb mic"), Some(0));
        assert_eq!(match_device(&names, "webcam"), None);
    }
}
