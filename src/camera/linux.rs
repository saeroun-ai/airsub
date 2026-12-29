//! Linux: pictures come from V4L2 and go to a device of v4l2loopback, which every program takes for a camera, or to
//! PipeWire or both if asked for.
//!
//! Everything happens on one thread. It waits for the camera, takes the latest picture and hands it on at once, so that
//! there is never a queue. See docs/camera-linux.md.

mod capture;
mod convert;
mod devices;
mod loopback;
mod pipewire;
mod pod;
mod v4l2;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use super::test_frame;
use crate::config::CameraConfig;
use capture::Capture;
use convert::Scaler;
use loopback::Loopback;
use pipewire::PipeWire;

/// How soon a request to stop is noticed.
const STOP_CHECK: Duration = Duration::from_millis(100);
/// How soon a program that starts to watch is noticed.
const IDLE: Duration = Duration::from_millis(50);
/// A camera that sends nothing for so long is treated as unplugged. Starting one can take a few seconds.
const SILENCE: Duration = Duration::from_secs(5);
/// How often to look for a camera that was unplugged.
const RETRY: Duration = Duration::from_secs(1);

/// The pictures of the virtual camera.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Size {
    width: u32,
    height: u32,
    fps: u32,
}

impl Size {
    fn new(config: &CameraConfig) -> Result<Self> {
        let &CameraConfig {
            width, height, fps, ..
        } = config;
        let is_possible = |v: u32| v.is_multiple_of(2) && (16..=8192).contains(&v);
        ensure!(
            is_possible(width) && is_possible(height),
            "camera.width and camera.height must be even and from 16 to 8192, not {width}x{height}"
        );
        ensure!(
            (1..=240).contains(&fps),
            "camera.fps must be from 1 to 240, not {fps}"
        );
        Ok(Self { width, height, fps })
    }

    /// As BGRX.
    fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// Draws a picture on BGRX pixels with rows of the given number of bytes.
type Draw<'a> = &'a mut dyn FnMut(&mut [u8], usize);

/// Where pictures go.
trait Sink {
    /// Whether anyone wants pictures. An error: never again.
    fn is_ready(&mut self) -> Result<bool>;
    /// Hands on one picture, or drops it if the other side is busy. Does not wait.
    fn present(&mut self, draw: Draw) -> Result<()>;
}

/// Where pictures come from.
trait Source {
    /// Waits until `until` or for a new picture, and returns whether one has come.
    fn wait(&mut self, until: Instant) -> Result<bool>;
    /// Whether there is a picture that was not shown yet.
    fn has_new(&self) -> bool;
    /// How long to wait beyond the time for the next picture before showing the last one again.
    fn patience(&self, period: Duration) -> Duration;
    /// Gets the latest picture ready. False: there was none so far.
    fn prepare(&mut self) -> Result<bool>;
    /// Draws the picture. All of it is opaque.
    fn draw(&mut self, pixels: &mut [u8], stride: usize);
}

pub(super) fn list() -> Result<Vec<String>> {
    Ok(devices::labels(&devices::find()?))
}

pub(super) fn run(
    cfg: &CameraConfig,
    stop: &AtomicBool,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    let size = Size::new(cfg)?;
    let output = Output::parse(&cfg.output)?;
    let is_test = cfg.device == CameraConfig::TEST_DEVICE;
    let open_sink = || -> Result<(Box<dyn Sink>, _)> {
        let loopback = match output {
            Output::PipeWire => return Ok((Box::new(PipeWire::open(size)?), None)),
            Output::Both => {
                let both = Both::open(|| Loopback::open_own(size), || PipeWire::open(size))?;
                let number = both.first.number();
                return Ok((Box::new(both), Some(number)));
            }
            Output::Own => Loopback::open_own(size)?,
            Output::Loopback(path) => Loopback::open(&path, size)?,
        };
        let number = loopback.number();
        Ok((Box::new(loopback), Some(number)))
    };
    let open_source = |forbidden| -> Result<Box<dyn Source>> {
        Ok(if is_test {
            Box::new(TestSource { size, index: 0 })
        } else {
            Box::new(CameraSource::open(&cfg.device, size, forbidden)?)
        })
    };
    let (mut sink, mut source) = open(open_sink, open_source)?;
    drive(size.fps, source.as_mut(), sink.as_mut(), stop, compose)
}

/// The output first: no camera is turned on for one that cannot be used. It also tells which device must not be the
/// input.
fn open<O, I>(
    output: impl FnOnce() -> Result<(O, Option<u64>)>,
    input: impl FnOnce(Option<u64>) -> Result<I>,
) -> Result<(O, I)> {
    let (output, forbidden) = output()?;
    Ok((output, input(forbidden)?))
}

#[derive(Debug, PartialEq)]
enum Output {
    /// The device of v4l2loopback that is called "AirSub Camera", whatever its number. Nothing replaces it.
    Own,
    PipeWire,
    /// `Own` and `PipeWire` at once.
    Both,
    Loopback(PathBuf),
}

impl Output {
    fn parse(output: &str) -> Result<Self> {
        match output {
            "auto" | "v4l2" => Ok(Self::Own),
            "pipewire" => Ok(Self::PipeWire),
            "v4l2+pipewire" => Ok(Self::Both),
            path => match loopback::parse(path) {
                Some(path) => Ok(Self::Loopback(path)),
                None => bail!(
                    "camera.output must be \"auto\", \"v4l2\", \"pipewire\", \"v4l2+pipewire\" or a device such as \"/dev/video10\", not \"{path}\""
                ),
            },
        }
    }
}

/// Two outputs that get the same pictures. The first one sets the pace; the second one gets them while it wants them.
struct Both<A, B> {
    /// Must draw on rows without gaps, and draw every picture.
    first: A,
    second: B,
    /// As of the last time that it was asked.
    is_second_ready: bool,
}

impl<A: Sink, B: Sink> Both<A, B> {
    /// The second one only if the first one can be used, so that it does not show up for a moment.
    fn open(first: impl FnOnce() -> Result<A>, second: impl FnOnce() -> Result<B>) -> Result<Self> {
        Ok(Self {
            first: first()?,
            second: second()?,
            is_second_ready: false,
        })
    }
}

impl<A: Sink, B: Sink> Sink for Both<A, B> {
    fn is_ready(&mut self) -> Result<bool> {
        self.is_second_ready = self.second.is_ready()?;
        self.first.is_ready()
    }

    fn present(&mut self, draw: Draw) -> Result<()> {
        let mut result = Ok(());
        self.first.present(&mut |pixels, row| {
            draw(pixels, row);
            if self.is_second_ready {
                result = self.second.present(&mut |out, stride| {
                    convert::copy_rows(pixels, out, stride, row);
                });
            }
        })?;
        result
    }
}

/// Passes on pictures at the wanted rate until `stop`.
fn drive(
    fps: u32,
    source: &mut dyn Source,
    sink: &mut dyn Sink,
    stop: &AtomicBool,
    compose: &mut dyn FnMut(&mut [u8], usize),
) -> Result<()> {
    let period = Duration::from_secs(1) / fps;
    let mut pacer = None;
    while !stop.load(Ordering::Relaxed) {
        if !sink.is_ready()? {
            pacer = None;
            // Pictures from the camera are still taken, so that the first one shown is not an old one.
            source.wait(Instant::now() + IDLE)?;
            continue;
        }
        let pacer = pacer.get_or_insert_with(|| Pacer::new(period, Instant::now()));
        let patience = source.patience(period);
        let until = pacer.next(source.has_new(), patience);
        let has_come = source.wait(until.min(Instant::now() + STOP_CHECK))?;
        let now = Instant::now();
        if !pacer.is_due(now, source.has_new(), has_come, patience) {
            continue;
        }
        if source.prepare()? {
            sink.present(&mut |pixels, stride| {
                source.draw(pixels, stride);
                compose(pixels, stride);
            })?;
        }
        pacer.advance(now, has_come);
    }
    Ok(())
}

/// Decides when to show pictures: at the wanted rate, but in step with the camera, as waiting for the next beat of a
/// clock of its own would delay every picture.
struct Pacer {
    period: Duration,
    /// When the next picture is expected.
    due: Instant,
}

impl Pacer {
    fn new(period: Duration, now: Instant) -> Self {
        Self { period, due: now }
    }

    /// When to go on even if nothing comes from the camera.
    fn next(&self, has_new: bool, patience: Duration) -> Instant {
        if has_new {
            self.due
        } else {
            self.due + patience
        }
    }

    fn is_due(&self, now: Instant, has_new: bool, has_come: bool, patience: Duration) -> bool {
        // One that has just come may be a little early.
        now >= self.next(has_new, patience) || (has_come && now + self.period / 4 >= self.due)
    }

    /// To be called after each picture. `has_come`: it was shown the moment it came.
    fn advance(&mut self, now: Instant, has_come: bool) {
        let mut next = self.due + self.period;
        if has_come {
            // Follow the camera's clock, but not its jitter.
            if now >= self.due {
                next += (now - self.due).min(self.period) / 8;
            } else {
                next -= (self.due - now).min(self.period) / 8;
            }
        }
        // Do not catch up on what was missed.
        self.due = if next > now { next } else { now + self.period };
    }
}

/// The test picture.
struct TestSource {
    size: Size,
    index: u64,
}

impl Source for TestSource {
    fn wait(&mut self, until: Instant) -> Result<bool> {
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        Ok(false)
    }

    fn has_new(&self) -> bool {
        true
    }

    fn patience(&self, _: Duration) -> Duration {
        Duration::ZERO
    }

    fn prepare(&mut self) -> Result<bool> {
        Ok(true)
    }

    fn draw(&mut self, pixels: &mut [u8], stride: usize) {
        test_frame(
            pixels,
            stride,
            self.size.width,
            self.size.height,
            self.index,
        );
        self.index += 1;
    }
}

/// A real camera. If it is unplugged, the picture is black until it is back.
struct CameraSource {
    /// Identifies the camera, and only this one.
    id: String,
    name: String,
    size: Size,
    forbidden: Option<u64>,
    capture: Option<Capture>,
    /// When the last picture came, or when the camera was opened or looked for.
    since: Instant,
    /// The latest picture in the size of the virtual camera. Kept for when it has to be shown again, or when the
    /// following one is broken.
    picture: Vec<u8>,
    has_picture: bool,
    /// For cameras with other sizes: the original picture.
    original: Vec<u8>,
    scaler: Option<Scaler>,
    has_warned: bool,
}

impl CameraSource {
    fn open(wanted: &str, size: Size, forbidden: Option<u64>) -> Result<Self> {
        let cameras = devices::find()?;
        let camera = devices::select(&cameras, wanted)?;
        let mut source = Self {
            id: camera.id(),
            name: camera.name.clone(),
            size,
            forbidden,
            capture: None,
            since: Instant::now(),
            picture: vec![0; size.bytes()],
            has_picture: false,
            original: Vec::new(),
            scaler: None,
            has_warned: false,
        };
        source
            .start(camera)
            .with_context(|| format!("cannot use the camera \"{}\"", camera.name))?;
        Ok(source)
    }

    fn start(&mut self, camera: &devices::Camera) -> Result<()> {
        let capture = Capture::open(&camera.node, self.size, self.forbidden)?;
        let from = (capture.converter.width, capture.converter.height);
        let to = (self.size.width as usize, self.size.height as usize);
        (self.scaler, self.original) = if from == to {
            (None, Vec::new())
        } else {
            (Some(Scaler::new(from, to)), vec![0; from.0 * from.1 * 4])
        };
        self.capture = Some(capture);
        self.since = Instant::now();
        self.has_warned = false;
        Ok(())
    }

    /// The last picture must not stay: viewers would take it for the present.
    fn lose(&mut self, reason: &dyn std::fmt::Display) {
        log::warn!(
            "lost the camera \"{}\" ({reason}); the picture is black until it is back",
            self.name
        );
        self.capture = None;
        self.since = Instant::now();
        convert::fill_black(&mut self.picture);
        self.has_picture = true;
    }

    fn look_for_it(&mut self) {
        self.since = Instant::now();
        let result = devices::find().and_then(|cameras| {
            let camera = devices::select(&cameras, &self.id)?;
            // Without a permanent id, another camera may have the number now.
            ensure!(camera.name == self.name, "it is another camera");
            self.start(camera)
        });
        if let Err(e) = result {
            log::debug!("the camera is not back yet: {e:#}");
        }
    }
}

impl Source for CameraSource {
    fn wait(&mut self, until: Instant) -> Result<bool> {
        let Some(capture) = &mut self.capture else {
            if self.since.elapsed() >= RETRY {
                self.look_for_it();
            } else {
                std::thread::sleep(until.saturating_duration_since(Instant::now()));
            }
            return Ok(false);
        };
        match capture.wait(until.saturating_duration_since(Instant::now())) {
            Ok(true) => {
                self.since = Instant::now();
                return Ok(true);
            }
            Ok(false) if self.since.elapsed() >= SILENCE => self.lose(&"it sends no pictures"),
            Ok(false) => {}
            Err(e) => self.lose(&e),
        }
        Ok(false)
    }

    fn has_new(&self) -> bool {
        self.capture.as_ref().is_some_and(Capture::has_new)
    }

    fn patience(&self, period: Duration) -> Duration {
        match &self.capture {
            // It should come any moment.
            Some(c) if c.fps * period.as_secs_f64() > 0.9 => period / 2,
            // The camera is slower than the virtual one, so pictures are repeated all the time.
            _ => Duration::ZERO,
        }
    }

    fn prepare(&mut self) -> Result<bool> {
        let Some(capture) = &mut self.capture else {
            return Ok(self.has_picture);
        };
        let out = match self.scaler {
            Some(_) => &mut self.original,
            None => &mut self.picture,
        };
        match capture.read(out) {
            Ok(None) => {}
            Ok(Some(Ok(()))) => {
                if let Some(scaler) = &self.scaler {
                    scaler.scale(&self.original, &mut self.picture);
                }
                self.has_picture = true;
            }
            // Happens now and then with USB cameras.
            Ok(Some(Err(e))) => {
                if !std::mem::replace(&mut self.has_warned, true) {
                    log::warn!("skipping broken pictures from the camera: {e:#}");
                }
                // Without a scaler, it was decoded over the last good one.
                self.has_picture &= self.scaler.is_some();
            }
            Err(e) => self.lose(&e),
        }
        Ok(self.has_picture)
    }

    fn draw(&mut self, pixels: &mut [u8], stride: usize) {
        let row = self.size.width as usize * 4;
        convert::copy_rows(&self.picture, pixels, stride, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const MS: Duration = Duration::from_millis(1);
    const PERIOD: Duration = Duration::from_millis(40);

    fn config() -> CameraConfig {
        CameraConfig {
            device: "test".into(),
            width: 320,
            height: 180,
            fps: 100,
            ..CameraConfig::default()
        }
    }

    #[test]
    fn settings_are_checked_before_anything_is_opened() {
        let stop = AtomicBool::new(true);
        let run = |config: CameraConfig| run(&config, &stop, &mut |_, _| panic!("no picture"));
        for (width, height, fps) in [
            (321, 180, 30),
            (320, 0, 30),
            (320, 180, 0),
            (99998, 180, 30),
        ] {
            let config = CameraConfig {
                width,
                height,
                fps,
                ..config()
            };
            assert!(run(config).is_err(), "{width}x{height} {fps}");
        }
        for output in [
            "",
            "obs",
            "V4L2",
            "/dev/sda",
            "/tmp/video1",
            "/dev/video1/../null",
        ] {
            let config = CameraConfig {
                output: output.into(),
                ..config()
            };
            let error = run(config).unwrap_err().to_string();
            assert!(error.contains("camera.output"), "{error}");
        }
    }

    #[test]
    fn outputs() {
        assert_eq!(CameraConfig::default().output, "auto");
        assert_eq!(Output::parse("auto").unwrap(), Output::Own);
        assert_eq!(Output::parse("v4l2").unwrap(), Output::Own);
        assert_eq!(Output::parse("pipewire").unwrap(), Output::PipeWire);
        let loopback = Output::Loopback("/dev/video10".into());
        assert_eq!(Output::parse("/dev/video10").unwrap(), loopback);
        assert_eq!(Output::parse("v4l2+pipewire").unwrap(), Output::Both);
        for wrong in [
            "pipewire+v4l2",
            "v4l2 + pipewire",
            "v4l2+pipewire ",
            " v4l2+pipewire",
            "V4L2+PipeWire",
            "v4l2+",
            "+pipewire",
            "v4l2,pipewire",
            "auto+pipewire",
            "/dev/video10+pipewire",
            "v4l2+pipewire+v4l2",
        ] {
            let error = Output::parse(wrong).unwrap_err().to_string();
            assert!(error.contains("\"v4l2+pipewire\""), "{error}");
            assert!(error.contains(&format!("not \"{wrong}\"")), "{error}");
        }
    }

    #[test]
    fn no_input_is_opened_without_an_output() {
        let failed = open::<(), ()>(|| bail!("no output"), |_| panic!("opened the input"));
        assert_eq!(failed.unwrap_err().to_string(), "no output");
        let opened = open(|| Ok(("output", Some(7))), Ok).unwrap();
        assert_eq!(opened, ("output", Some(7)));
    }

    #[test]
    fn both_outputs_are_opened_before_the_input() {
        let open_without = |missing: &str| {
            let order = RefCell::new(Vec::new());
            let step = |name: &'static str| {
                order.borrow_mut().push(name);
                ensure!(name != missing, "no {name}");
                Ok(Half::default())
            };
            let opened = open(
                || Ok((Both::open(|| step("first"), || step("second"))?, Some(7))),
                |forbidden| step("input").map(|_| forbidden),
            );
            let result = opened.map(|(_, forbidden)| forbidden);
            (result.map_err(|e| e.to_string()), order.into_inner())
        };
        let failed = |name: &str| Err(format!("no {name}"));
        assert_eq!(open_without("first"), (failed("first"), vec!["first"]));
        let without_second = (failed("second"), vec!["first", "second"]);
        assert_eq!(open_without("second"), without_second);
        let all = vec!["first", "second", "input"];
        assert_eq!(open_without("input"), (failed("input"), all.clone()));
        assert_eq!(open_without(""), (Ok(Some(7)), all));
    }

    /// Sends test pictures to a real output for 12 seconds, while other programs come and go. See docs/camera-linux.md.
    /// Only PipeWire tells whether anyone watches; v4l2loopback gets pictures all the time.
    #[test]
    #[ignore = "needs v4l2loopback, or PipeWire and a program that watches"]
    fn live_output() {
        let variable = |name: &str| std::env::var(name).ok();
        let output = variable("AIRSUB_TEST_CAMERA_OUTPUT")
            .expect("AIRSUB_TEST_CAMERA_OUTPUT is v4l2, pipewire, v4l2+pipewire or /dev/videoN");
        let number = |name: &str| variable(name).map(|v| v.parse::<u32>().unwrap());
        let config = CameraConfig {
            device: "test".into(),
            output,
            width: number("AIRSUB_TEST_CAMERA_WIDTH").unwrap_or(1280),
            height: number("AIRSUB_TEST_CAMERA_HEIGHT").unwrap_or(720),
            fps: number("AIRSUB_TEST_CAMERA_FPS").unwrap_or(30),
            ..CameraConfig::default()
        };
        let stop = AtomicBool::new(false);
        let mut times = Vec::new();
        let mut compose = |pixels: &mut [u8], _: usize| {
            // Magenta in the corner, in place of subtitles.
            pixels[..8].copy_from_slice(&[255, 0, 255, 255, 255, 0, 255, 255]);
            times.push(Instant::now());
        };
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(12));
                stop.store(true, Ordering::Relaxed);
            });
            run(&config, &stop, &mut compose).unwrap();
        });
        let gaps: Vec<_> = times.windows(2).map(|t| t[1] - t[0]).collect();
        let watched: Vec<_> = gaps.iter().filter(|g| **g < MS * 300).collect();
        assert!(!watched.is_empty(), "nobody watched");
        let average = watched.iter().copied().sum::<Duration>() / watched.len() as u32;
        let worst = watched.iter().max().unwrap();
        eprintln!(
            "{} pictures, one every {average:?}, at most {worst:?}, {} pauses",
            times.len(),
            gaps.len() - watched.len()
        );
    }

    /// Runs the pacer against a camera, without waiting. Returns when pictures were shown, and how old they were.
    fn simulate(interval: Duration, patience: Duration, count: usize) -> Vec<(Duration, Duration)> {
        let start = Instant::now();
        let mut pacer = Pacer::new(PERIOD, start);
        let (mut now, mut taken) = (start, 0);
        let mut unused: Option<Instant> = None;
        let mut last = start;
        let mut shown = Vec::new();
        while shown.len() < count {
            let arrival = start + interval * (taken + 1);
            let until = pacer.next(unused.is_some(), patience).max(now);
            let has_come = arrival <= until;
            now = if has_come { arrival.max(now) } else { until };
            if has_come {
                taken += 1;
                unused = Some(arrival);
            }
            if pacer.is_due(now, unused.is_some(), has_come, patience) {
                last = unused.take().unwrap_or(last);
                shown.push((now - start, now - last));
                pacer.advance(now, has_come);
            }
        }
        shown
    }

    fn per_second(shown: &[(Duration, Duration)]) -> f64 {
        let (first, last) = (shown[0].0, shown[shown.len() - 1].0);
        (shown.len() - 1) as f64 / (last - first).as_secs_f64()
    }

    #[test]
    fn pictures_are_shown_the_moment_they_come() {
        // Even if the camera's clock is a little off.
        for micros in [39_800, 40_000, 40_200] {
            let shown = simulate(Duration::from_micros(micros), PERIOD / 2, 500);
            let settled = &shown[20..];
            let late = settled.iter().filter(|(_, age)| !age.is_zero()).count();
            assert_eq!(late, 0, "{micros}");
            let rate = per_second(settled);
            assert!((rate - 25.0).abs() < 0.3, "{rate}");
        }
    }

    #[test]
    fn the_rate_is_the_wanted_one_with_faster_and_slower_cameras() {
        for (interval, patience) in [(20, PERIOD / 2), (16, PERIOD / 2), (100, Duration::ZERO)] {
            let shown = simulate(MS * interval, patience, 500);
            let rate = per_second(&shown[20..]);
            assert!((24.0..27.0).contains(&rate), "{interval}: {rate}");
            // Never older than the camera's interval and the wanted one.
            let oldest = shown[20..].iter().map(|s| s.1).max().unwrap();
            assert!(oldest <= MS * interval + PERIOD, "{interval}: {oldest:?}");
        }
    }

    #[test]
    fn missed_pictures_are_not_made_up_for() {
        let start = Instant::now();
        let mut pacer = Pacer::new(PERIOD, start);
        let late = start + MS * 1000;
        assert!(pacer.is_due(late, true, false, Duration::ZERO));
        pacer.advance(late, false);
        assert_eq!(pacer.next(true, Duration::ZERO), late + PERIOD);
        assert!(!pacer.is_due(late + MS, true, false, Duration::ZERO));
    }

    /// Someone watches from the second question on, and for `count` pictures.
    struct FakeSink {
        questions: u32,
        pictures: Rc<RefCell<Vec<Vec<u8>>>>,
        size: Size,
        count: usize,
    }

    impl Sink for FakeSink {
        fn is_ready(&mut self) -> Result<bool> {
            self.questions += 1;
            ensure!(self.pictures.borrow().len() < self.count, "disconnected");
            Ok(self.questions > 1)
        }

        fn present(&mut self, draw: Draw) -> Result<()> {
            let mut picture = vec![0; self.size.bytes()];
            draw(&mut picture, self.size.width as usize * 4);
            self.pictures.borrow_mut().push(picture);
            Ok(())
        }
    }

    #[test]
    fn test_pictures_arrive_on_time_and_composed() {
        let size = Size::new(&config()).unwrap();
        let pictures = Rc::new(RefCell::new(Vec::new()));
        let mut sink = FakeSink {
            questions: 0,
            pictures: pictures.clone(),
            size,
            count: 20,
        };
        let mut composed = 0;
        let start = Instant::now();
        let result = drive(
            size.fps,
            &mut TestSource { size, index: 0 },
            &mut sink,
            &AtomicBool::new(false),
            &mut |pixels, stride| {
                assert_eq!(stride, 320 * 4);
                assert!(pixels.chunks_exact(4).all(|p| p[3] == 255));
                pixels[..3].copy_from_slice(b"sub");
                composed += 1;
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "disconnected");
        // 19 intervals of 10 ms. There is no upper limit, as the computer may be busy.
        assert!(start.elapsed() >= MS * 190, "{:?}", start.elapsed());
        let pictures = pictures.borrow();
        assert_eq!(composed, pictures.len());
        assert!(pictures.iter().all(|p| p[..3] == *b"sub"));
        assert!(pictures.windows(2).all(|p| p[0] != p[1]));
    }

    #[test]
    fn stops_promptly_when_nobody_watches() {
        struct Nobody;
        impl Sink for Nobody {
            fn is_ready(&mut self) -> Result<bool> {
                Ok(false)
            }
            fn present(&mut self, _: Draw) -> Result<()> {
                unreachable!()
            }
        }
        let size = Size::new(&config()).unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let running = scope.spawn(|| {
                let source = &mut TestSource { size, index: 0 };
                drive(30, source, &mut Nobody, &stop, &mut |_, _| unreachable!())
            });
            std::thread::sleep(MS * 20);
            let stopping = Instant::now();
            stop.store(true, Ordering::Relaxed);
            running.join().unwrap().unwrap();
            assert!(stopping.elapsed() < Duration::from_secs(1));
        });
    }

    const SMALL: Size = Size {
        width: 4,
        height: 2,
        fps: 240,
    };

    /// A stand-in for one of two outputs. The test keeps a handle to what it does and gets.
    #[derive(Clone, Default)]
    struct Half(Rc<RefCell<HalfState>>);

    #[derive(Default)]
    struct HalfState {
        is_watched: bool,
        /// Drops pictures without drawing them.
        is_busy: bool,
        /// "is_ready" or "present".
        failing: &'static str,
        /// Bytes between rows.
        gap: usize,
        /// Calls of `present`.
        calls: usize,
        /// Without gaps.
        pictures: Vec<Vec<u8>>,
    }

    impl Half {
        fn watched() -> Self {
            let half = Self::default();
            half.0.borrow_mut().is_watched = true;
            half
        }

        fn pictures(&self) -> Vec<Vec<u8>> {
            self.0.borrow().pictures.clone()
        }
    }

    impl Sink for Half {
        fn is_ready(&mut self) -> Result<bool> {
            let state = self.0.borrow();
            ensure!(state.failing != "is_ready", "is_ready failed");
            Ok(state.is_watched)
        }

        fn present(&mut self, draw: Draw) -> Result<()> {
            self.0.borrow_mut().calls += 1;
            if self.0.borrow().is_busy {
                return Ok(());
            }
            let row = SMALL.width as usize * 4;
            let stride = row + self.0.borrow().gap;
            let mut pixels = vec![7; stride * SMALL.height as usize];
            // Not borrowed here, as the test changes the state while a picture is drawn.
            draw(&mut pixels, stride);
            let mut state = self.0.borrow_mut();
            ensure!(state.failing != "present", "present failed");
            assert!(
                pixels
                    .chunks(stride)
                    .all(|r| r[row..].iter().all(|b| *b == 7))
            );
            let rows = pixels.chunks(stride).flat_map(|r| &r[..row]);
            state.pictures.push(rows.copied().collect());
            Ok(())
        }
    }

    /// Every picture is different, and so are its rows.
    #[derive(Default)]
    struct CountingSource {
        prepared: usize,
        drawn: usize,
    }

    impl CountingSource {
        /// The picture with this number, counted from 1, after `compose`.
        fn composed(number: usize) -> Vec<u8> {
            let row = |y: u8| [number as u8, y, 0, 255].repeat(SMALL.width as usize);
            let mut picture: Vec<u8> = (0..SMALL.height as u8).flat_map(row).collect();
            picture[..3].copy_from_slice(b"sub");
            picture
        }
    }

    impl Source for CountingSource {
        fn wait(&mut self, until: Instant) -> Result<bool> {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
            Ok(false)
        }

        fn has_new(&self) -> bool {
            true
        }

        fn patience(&self, _: Duration) -> Duration {
            Duration::ZERO
        }

        fn prepare(&mut self) -> Result<bool> {
            self.prepared += 1;
            Ok(true)
        }

        fn draw(&mut self, pixels: &mut [u8], stride: usize) {
            self.drawn += 1;
            for (y, row) in pixels.chunks_mut(stride).enumerate() {
                for pixel in row[..SMALL.width as usize * 4].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&[self.drawn as u8, y as u8, 0, 255]);
                }
            }
        }
    }

    /// Sends 9 pictures to both, unless one fails. `during` is called with the number of each while it is composed.
    fn drive_both(first: &Half, second: &Half, during: impl Fn(usize)) -> Result<()> {
        let mut both = Both::open(|| Ok(first.clone()), || Ok(second.clone()))?;
        let mut source = CountingSource::default();
        let stop = AtomicBool::new(false);
        let mut composed = 0;
        let result = drive(
            SMALL.fps,
            &mut source,
            &mut both,
            &stop,
            &mut |pixels, _| {
                pixels[..3].copy_from_slice(b"sub");
                composed += 1;
                during(composed);
                stop.store(composed == 9, Ordering::Relaxed);
            },
        );
        // Once for each picture, however many outputs get it.
        let calls = first.0.borrow().calls;
        assert_eq!((source.prepared, source.drawn), (calls, calls));
        assert_eq!(composed, calls);
        result
    }

    fn pictures(numbers: impl Iterator<Item = usize>) -> Vec<Vec<u8>> {
        numbers.map(CountingSource::composed).collect()
    }

    #[test]
    fn both_outputs_get_the_same_pictures() {
        for gap in [0, 12] {
            let (first, second) = (Half::watched(), Half::watched());
            second.0.borrow_mut().gap = gap;
            drive_both(&first, &second, |_| {}).unwrap();
            assert_eq!(first.pictures(), pictures(1..=9));
            assert_eq!(second.pictures(), pictures(1..=9), "{gap}");
        }
    }

    #[test]
    fn viewers_of_the_second_output_come_and_go() {
        let (first, second) = (Half::watched(), Half::default());
        drive_both(&first, &second, |_| {}).unwrap();
        assert_eq!(first.pictures(), pictures(1..=9));
        assert_eq!(second.0.borrow().calls, 0);

        let (first, second) = (Half::watched(), Half::default());
        // From the next picture on.
        let during = |number| match number {
            3 => second.0.borrow_mut().is_watched = true,
            6 => second.0.borrow_mut().is_watched = false,
            _ => {}
        };
        drive_both(&first, &second, during).unwrap();
        assert_eq!(first.pictures(), pictures(1..=9));
        assert_eq!(second.pictures(), pictures(4..=6));
        assert_eq!(second.0.borrow().calls, 3);
    }

    #[test]
    fn a_busy_second_output_does_not_hold_up_the_first() {
        let (first, second) = (Half::watched(), Half::watched());
        let during = |number| second.0.borrow_mut().is_busy = (3..=6).contains(&number);
        drive_both(&first, &second, during).unwrap();
        assert_eq!(first.pictures(), pictures(1..=9));
        assert_eq!(second.0.borrow().calls, 9);
        assert_eq!(second.pictures(), pictures((1..=2).chain(7..=9)));
    }

    #[test]
    fn a_failure_of_either_output_ends_the_run() {
        for failing in ["is_ready", "present"] {
            for is_first in [true, false] {
                let (first, second) = (Half::watched(), Half::watched());
                let broken = if is_first { &first } else { &second };
                let during = |number| {
                    if number == 3 {
                        broken.0.borrow_mut().failing = failing;
                    }
                };
                let error = drive_both(&first, &second, during).unwrap_err();
                assert_eq!(error.to_string(), format!("{failing} failed"));
                assert_eq!(first.0.borrow().calls, 3, "{failing} {is_first}");
                // The other one still gets the picture.
                let other = if is_first { &second } else { &first };
                assert_eq!(other.pictures(), pictures(1..=3));
            }
        }
        // Also if nobody watches there.
        let (first, second) = (Half::watched(), Half::default());
        second.0.borrow_mut().failing = "is_ready";
        let error = drive_both(&first, &second, |_| {}).unwrap_err();
        assert_eq!(error.to_string(), "is_ready failed");
    }
}
