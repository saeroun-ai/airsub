//! The thread that the platform's camera code runs on. It waits neither for the recognizer nor for the screen.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};

use super::Captions;
use crate::config::CameraConfig;

/// Drivers may take a moment to let go of a camera. After this long, the program ends without waiting for them.
const PATIENCE: Duration = Duration::from_secs(5);

/// Stops the camera when dropped.
pub struct Worker {
    stop: Arc<AtomicBool>,
    /// Disconnected at the end of the thread.
    running: Receiver<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if self.running.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
            log::warn!("the camera does not stop; not waiting for it any longer");
        }
    }
}

pub(super) fn spawn<R>(
    config: &CameraConfig,
    captions: Arc<Captions>,
    run: R,
    failed: impl FnOnce(String) + Send + 'static,
) -> Result<Worker>
where
    R: FnOnce(&CameraConfig, &AtomicBool, &mut dyn FnMut(&mut [u8], usize)) -> Result<()>
        + Send
        + 'static,
{
    let config = config.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let (ended, running) = bounded(0);
    let worker = Worker {
        stop: stop.clone(),
        running,
    };
    std::thread::Builder::new()
        .name("airsub-camera".into())
        .spawn(move || {
            let _ended = ended;
            let width = config.width as usize;
            let mut is_first = true;
            let mut compose = |picture: &mut [u8], stride: usize| {
                captions.draw(picture, stride, width, Instant::now());
                if std::mem::take(&mut is_first) {
                    log::debug!("the virtual camera shows its first picture");
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| run(&config, &stop, &mut compose)));
            let is_asked = stop.load(Ordering::Relaxed);
            match result {
                Ok(Err(e)) if is_asked => log::debug!("while stopping the camera: {e:#}"),
                Ok(Err(e)) => failed(format!("the virtual camera failed: {e:#}")),
                Ok(Ok(())) if is_asked => {}
                Ok(Ok(())) => failed("the virtual camera stopped by itself".into()),
                Err(_) => failed("the virtual camera failed: internal error, see above".into()),
            }
        })
        .context("cannot start the camera thread")?;
    Ok(worker)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Caption, test_frame};
    use crate::position::{Position, Vertical};
    use anyhow::bail;
    use tiny_skia::{Color, Pixmap};

    fn config() -> CameraConfig {
        CameraConfig {
            device: "test".into(),
            width: 320,
            height: 180,
            ..CameraConfig::default()
        }
    }

    /// Like a platform's camera, but the pictures go to `sink`.
    fn stream(
        config: &CameraConfig,
        stop: &AtomicBool,
        compose: &mut dyn FnMut(&mut [u8], usize),
        sink: &crossbeam_channel::Sender<Vec<u8>>,
    ) -> Result<()> {
        let stride = config.width as usize * 4 + 64;
        let mut picture = vec![0; stride * config.height as usize];
        for i in 0.. {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            test_frame(&mut picture, stride, config.width, config.height, i);
            compose(&mut picture, stride);
            let _ = sink.try_send(picture.clone());
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    #[test]
    fn pictures_keep_coming_with_and_without_subtitles() {
        let (sink, pictures) = bounded(0);
        let captions = Arc::new(Captions::default());
        let worker = spawn(
            &config(),
            captions.clone(),
            move |config, stop, compose| stream(config, stop, compose, &sink),
            |e| panic!("{e}"),
        )
        .unwrap();
        let next = || pictures.recv_timeout(Duration::from_secs(10)).unwrap();
        // Magenta is in none of the bars at the bottom.
        let has_caption = |picture: Vec<u8>| {
            let mut pixels = picture.chunks_exact(4);
            pixels.any(|p| p == [255, 0, 255, 255])
        };
        for _ in 0..3 {
            assert!(!has_caption(next()));
        }

        let mut image = Pixmap::new(40, 10).unwrap();
        image.fill(Color::from_rgba8(255, 0, 255, 255));
        let position = Position {
            x: 0.5,
            y: Vertical::At(1.0),
        };
        let hold = Instant::now() + Duration::from_secs(60);
        let caption = Caption::new(&image, position, (320, 180), 1.0, hold, Duration::ZERO);
        captions.set(caption);
        next(); // may be from before
        for _ in 0..3 {
            assert!(has_caption(next()));
        }
        captions.set(None);
        next();
        assert!(!has_caption(next()));

        let stopping = Instant::now();
        drop(worker);
        assert!(stopping.elapsed() < Duration::from_secs(2));
        assert!(pictures.recv().is_err(), "the thread has ended");
    }

    #[test]
    fn every_unexpected_end_is_reported_once() {
        type Run = fn(&CameraConfig, &AtomicBool, &mut dyn FnMut(&mut [u8], usize)) -> Result<()>;
        let cases: [(Run, &str); 3] = [
            (|_, _, _| bail!("no such camera"), "no such camera"),
            (|_, _, _| Ok(()), "by itself"),
            (|_, _, _| panic!("on purpose"), "internal error"),
        ];
        for (run, expected) in cases {
            let (report, reports) = bounded(1);
            let worker = spawn(&config(), Arc::default(), run, move |message| {
                report.send(message).unwrap();
            })
            .unwrap();
            let message = reports.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(message.contains(expected), "{message}");
            drop(worker);
            assert!(reports.recv().is_err());
        }
    }

    #[test]
    fn errors_while_stopping_are_not_failures() {
        let run = |_: &CameraConfig, stop: &AtomicBool, _: &mut dyn FnMut(&mut [u8], usize)| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            bail!("the stream was cut off")
        };
        let worker = spawn(&config(), Arc::default(), run, |e| panic!("{e}")).unwrap();
        drop(worker);
    }
}
