//! Output to a device of the v4l2loopback kernel module, which other programs take for a camera like any other.
//!
//! With the module's option exclusive_caps=1, a device says that it is an output until someone writes to it, and from
//! then on that it is a camera. Browsers leave out devices that say both, which is what they do without the option.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};

use super::convert::write_yuy2;
use super::v4l2::{self, Capability, Device, PixFormat};
use super::{Draw, Sink, Size, devices};
use crate::camera::NAME;

/// Accepts `/dev/videoN` only.
pub fn parse(output: &str) -> Option<PathBuf> {
    let number = output.strip_prefix("/dev/video")?;
    let is_number = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| output.into())
}

/// Writing to anything else could reach a real device.
fn check(capability: &Capability) -> Result<()> {
    ensure!(
        capability.is_loopback(),
        "it belongs to \"{}\" and is not a virtual camera of v4l2loopback",
        capability.driver()
    );
    ensure!(
        capability.is_output(),
        "another program is already sending pictures to it. Close that and try again"
    );
    Ok(())
}

/// To be asked while pictures are sent. Before, or after a writer has left, it may say both even with exclusive_caps=1.
fn is_ambiguous(capability: &Capability) -> bool {
    capability.is_capture() && capability.is_output()
}

fn explain(error: io::Error) -> anyhow::Error {
    let reason = match error.kind() {
        io::ErrorKind::NotFound => {
            "it does not exist. Is the kernel module v4l2loopback loaded? See docs/camera-linux.md"
        }
        io::ErrorKind::PermissionDenied => {
            "no permission to write to it. Is your user in the group `video`?"
        }
        io::ErrorKind::ResourceBusy => "too many programs are using it. Close some and try again",
        _ => return error.into(),
    };
    anyhow!(reason)
}

/// Finds the device called "AirSub Camera". Goes by the names in `sys`, so that no other device is opened.
fn find(sys: &Path, open: impl Fn(&Path) -> io::Result<Device>) -> Result<(PathBuf, Device)> {
    let directory = sys.join("class/video4linux");
    let nodes = devices::nodes(&directory).context("cannot look for the virtual camera")?;
    let mut found = Vec::new();
    let mut other = None;
    for node in nodes {
        let name = std::fs::read_to_string(directory.join(&node).join("name")).unwrap_or_default();
        if name.strip_suffix('\n').unwrap_or(&name) != NAME {
            continue;
        }
        let path = Path::new("/dev").join(node);
        let device = open(&path);
        // Writing to hardware is out of the question, whatever it is called.
        if let Ok(Device { capability, .. }) = &device
            && !(capability.is_loopback() && capability.name() == NAME)
        {
            other = Some((path, capability.driver()));
            continue;
        }
        found.push((path, device));
    }
    if found.len() > 1 {
        let paths: Vec<_> = found.iter().map(|(p, _)| p.display().to_string()).collect();
        bail!(
            "several devices are called \"{NAME}\": {}. Name the one to use, such as --camera-output {}",
            paths.join(", "),
            paths[0]
        );
    }
    let Some((path, device)) = found.pop() else {
        if let Some((path, driver)) = other {
            bail!(
                "{} is called \"{NAME}\", but belongs to \"{driver}\" and is not a virtual camera of v4l2loopback",
                path.display()
            );
        }
        ensure!(
            sys.join("module/v4l2loopback").exists(),
            "there is no \"{NAME}\", as the kernel module v4l2loopback is not loaded"
        );
        bail!(
            "v4l2loopback is loaded, but none of its devices is called \"{NAME}\". modprobe does not change a module that is already loaded"
        );
    };
    let device = device.map_err(|e| explain(e).context(cannot_use(&path)))?;
    Ok((path, device))
}

fn cannot_use(path: &Path) -> String {
    format!("cannot use \"{NAME}\" ({})", path.display())
}

/// Follows every reason why the device called "AirSub Camera" cannot be used.
fn advice() -> String {
    format!(
        "\n  To set it up: sudo modprobe v4l2loopback exclusive_caps=1 card_label=\"{NAME}\"\
         \n  If the module is already loaded, and for everything else: docs/camera-linux.md\
         \n  PipeWire instead, for programs that take cameras from it: --camera-output pipewire"
    )
}

pub struct Loopback {
    device: Device,
    size: Size,
    /// What `compose` draws on.
    picture: Vec<u8>,
    /// What the device gets.
    encoded: Vec<u8>,
}

impl Loopback {
    /// Whichever number the device called "AirSub Camera" has.
    pub fn open_own(size: Size) -> Result<Self> {
        Self::open_own_in(Path::new("/sys"), Device::open, size)
    }

    fn open_own_in(
        sys: &Path,
        open: impl Fn(&Path) -> io::Result<Device>,
        size: Size,
    ) -> Result<Self> {
        let loopback = find(sys, open).and_then(|(path, device)| {
            Self::start(device, &path, size).with_context(|| cannot_use(&path))
        });
        loopback.map_err(|e| anyhow!("{e:#}{}", advice()))
    }

    pub fn open(path: &Path, size: Size) -> Result<Self> {
        let device = Device::open(path).map_err(explain);
        device
            .and_then(|device| Self::start(device, path, size))
            .with_context(|| format!("cannot use camera.output {}", path.display()))
    }

    fn start(device: Device, path: &Path, size: Size) -> Result<Self> {
        check(&device.capability)?;
        let stride = size.width * 2;
        let wanted = PixFormat {
            width: size.width,
            height: size.height,
            pixelformat: v4l2::YUYV,
            field: v4l2::FIELD_NONE,
            bytesperline: stride,
            sizeimage: stride * size.height,
            colorspace: v4l2::COLORSPACE_SMPTE170M,
            private: v4l2::PRIVATE_MAGIC,
            flags: 0,
            encoding: v4l2::ENCODING_601,
            quantization: v4l2::RANGE_LIMITED,
            transfer: v4l2::TRANSFER_709,
        };
        let actual = match device.set_format(v4l2::OUTPUT, wanted) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                bail!("another program is using it. Close that and try again")
            }
            actual => actual.context("it does not accept the format")?,
        };
        let shape = |p: &PixFormat| (p.width, p.height, p.pixelformat);
        ensure!(
            shape(&actual) == shape(&wanted),
            "it is fixed to {}x{} {}. Close the programs that use it, or set camera.width and camera.height to that",
            actual.width,
            actual.height,
            v4l2::fourcc_name(actual.pixelformat)
        );
        // Only informs the programs that use it.
        if let Err(e) = device.set_rate(v4l2::OUTPUT, size.fps.into()) {
            log::debug!("cannot set the rate of {}: {e}", path.display());
        }
        let mut loopback = Self {
            device,
            size,
            picture: vec![0; size.bytes()],
            encoded: vec![0; wanted.sizeimage as usize],
        };
        // A black picture makes the device a camera for other programs now, not when the real camera is ready. Some
        // versions of the module only notice here that there is another writer.
        let is_written = loopback
            .send()
            .context("it takes no pictures. Another program may be sending some already")?;
        if is_written && loopback.device.ask().is_ok_and(|c| is_ambiguous(&c)) {
            log::warn!(
                "{} says that it is an output as well as a camera, so many browsers do not list it. \
                 v4l2loopback needs exclusive_caps=1 for this device: see docs/camera-linux.md",
                path.display()
            );
        }
        log::info!(
            "virtual camera: {} ({}), {}x{}, {} pictures per second",
            loopback.device.capability.name(),
            path.display(),
            size.width,
            size.height,
            size.fps
        );
        Ok(loopback)
    }

    /// Hands on what is in `picture`. False: the device was busy, and the picture is dropped.
    fn send(&mut self) -> io::Result<bool> {
        let width = self.size.width as usize;
        write_yuy2(&self.picture, width, &mut self.encoded, width * 2);
        match self.device.file().write(&self.encoded) {
            Ok(n) if n == self.encoded.len() => Ok(true),
            Ok(n) => {
                let length = self.encoded.len();
                Err(io::Error::other(format!("it took {n} of {length} bytes")))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    pub fn number(&self) -> u64 {
        self.device.number
    }
}

impl Sink for Loopback {
    /// The module does not tell whether anyone is watching.
    fn is_ready(&mut self) -> Result<bool> {
        Ok(true)
    }

    fn present(&mut self, draw: Draw) -> Result<()> {
        draw(&mut self.picture, self.size.width as usize * 4);
        // If it was dropped, the next one is more recent anyway.
        self.send().context("cannot write to the virtual camera")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_video_nodes_are_outputs() {
        assert_eq!(parse("/dev/video10"), Some("/dev/video10".into()));
        for wrong in [
            "/dev/video",
            "/dev/video1/../sda",
            "/dev/video-1",
            "/dev/sda",
            "/tmp/video1",
            "video1",
            "/dev/video1 ",
            "/dev/v4l/by-id/x",
            "",
        ] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn real_cameras_are_never_written_to() {
        const OUTPUT: u32 = v4l2::CAP_OUTPUT | 0x0100_0000;
        let error = |c: Capability| check(&c).unwrap_err().to_string();
        assert!(check(&Capability::fake("v4l2 loopback", OUTPUT, 0)).is_ok());
        let webcam = error(Capability::fake("uvcvideo", v4l2::CAP_CAPTURE, 0));
        assert!(webcam.contains("uvcvideo"), "{webcam}");
        // Hardware with an output, such as a video encoder or an HDMI card.
        assert!(error(Capability::fake("bcm2835-codec", OUTPUT, 0)).contains("not a virtual"));
        // With exclusive_caps=1, it looks like a camera as long as someone writes to it.
        let taken = error(Capability::fake("v4l2 loopback", v4l2::CAP_CAPTURE, 0));
        assert!(taken.contains("another program"), "{taken}");
    }

    const SIZE: Size = Size {
        width: 320,
        height: 180,
        fps: 30,
    };
    const STREAMING: u32 = 0x0400_0000;
    const IDLE: u32 = v4l2::CAP_OUTPUT | 0x0100_0000 | STREAMING;
    const WRITTEN: u32 = v4l2::CAP_CAPTURE | 0x0100_0000 | STREAMING;

    /// A copy of the part of /sys that matters, with these devices.
    fn sys(is_loaded: bool, names: &[(u32, &str)]) -> tempfile::TempDir {
        let sys = tempfile::tempdir().unwrap();
        if is_loaded {
            std::fs::create_dir_all(sys.path().join("module/v4l2loopback")).unwrap();
        }
        for (number, name) in names {
            let node = sys.path().join(format!("class/video4linux/video{number}"));
            std::fs::create_dir_all(&node).unwrap();
            std::fs::write(node.join("name"), format!("{name}\n")).unwrap();
        }
        sys
    }

    fn own(caps: u32) -> io::Result<Device> {
        let capability = Capability::fake("v4l2 loopback", caps, 0).called(NAME);
        Ok(Device::fake(capability))
    }

    /// The whole message, as `airsub` shows it.
    fn failure(sys: &tempfile::TempDir, open: impl Fn(&Path) -> io::Result<Device>) -> String {
        let error = Loopback::open_own_in(sys.path(), open, SIZE).err().unwrap();
        let message = format!("{error:#}");
        for hint in [
            "sudo modprobe v4l2loopback exclusive_caps=1 card_label=\"AirSub Camera\"",
            "docs/camera-linux.md",
            "--camera-output pipewire",
        ] {
            assert!(message.contains(hint), "{message}");
        }
        message
    }

    #[test]
    fn the_own_device_is_found_by_its_name_alone() {
        for number in [0, 3, 42] {
            let sys = sys(
                true,
                &[
                    (number, NAME),
                    (number + 1, "OBS Virtual Camera"),
                    (number + 2, "HD Webcam"),
                    (number + 3, "AirSub Camera 2"),
                    (number + 4, "airsub camera"),
                    (number + 5, " AirSub Camera"),
                    (number + 6, ""),
                ],
            );
            // With exclusive_caps=1, without it or with a viewer that stayed, and written to.
            for caps in [IDLE, IDLE | WRITTEN, WRITTEN] {
                let (path, device) = find(sys.path(), |path| {
                    assert_eq!(path, Path::new(&format!("/dev/video{number}")));
                    own(caps)
                })
                .unwrap();
                assert_eq!(path, Path::new(&format!("/dev/video{number}")));
                assert_eq!(device.capability.caps(), caps);
            }
        }
    }

    #[test]
    fn without_the_own_device_nothing_is_opened() {
        let nothing = |path: &Path| panic!("opened {}", path.display());
        for names in [&[][..], &[(0, "HD Webcam")]] {
            let error = failure(&sys(false, names), nothing);
            assert!(error.contains("v4l2loopback is not loaded"), "{error}");
        }
        for names in [&[][..], &[(0, "HD Webcam"), (9, "OBS Virtual Camera")]] {
            let error = failure(&sys(true, names), nothing);
            assert!(error.contains("none of its devices"), "{error}");
            assert!(error.contains("already loaded"), "{error}");
        }
    }

    #[test]
    fn several_devices_with_the_name_are_not_chosen_from() {
        let sys = sys(true, &[(7, NAME), (12, NAME), (1, "HD Webcam")]);
        // Also if some cannot be opened.
        for number in ["7", "12", "none"] {
            let error = failure(&sys, |path| {
                if path.ends_with(format!("video{number}")) {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                own(IDLE)
            });
            assert!(error.contains("/dev/video7, /dev/video12"), "{error}");
            assert!(error.contains("--camera-output /dev/video7"), "{error}");
        }
    }

    #[test]
    fn hardware_with_the_name_is_not_the_own_device() {
        let open = |path: &Path| {
            if path.ends_with("video2") {
                return own(IDLE);
            }
            let hardware = Capability::fake("uvcvideo", IDLE, 0).called(NAME);
            Ok(Device::fake(hardware))
        };
        let error = failure(&sys(true, &[(1, NAME)]), open);
        assert!(
            error.contains("/dev/video1") && error.contains("uvcvideo"),
            "{error}"
        );
        let both = sys(true, &[(1, NAME), (2, NAME)]);
        assert_eq!(find(both.path(), open).unwrap().0, Path::new("/dev/video2"));
    }

    #[test]
    fn reasons_why_the_own_device_cannot_be_used() {
        let sys = sys(true, &[(5, NAME)]);
        let busy = failure(&sys, |_| own(WRITTEN));
        assert!(busy.contains("another program is already"), "{busy}");
        for (kind, expected) in [
            (io::ErrorKind::PermissionDenied, "group `video`"),
            (io::ErrorKind::ResourceBusy, "too many programs"),
            (io::ErrorKind::NotFound, "does not exist"),
        ] {
            let error = failure(&sys, |_| Err(kind.into()));
            assert!(error.contains(expected), "{error}");
            assert!(error.contains("\"AirSub Camera\" (/dev/video5)"), "{error}");
        }
        // The stand-in is no device, so it goes no further than this.
        let refused = failure(&sys, |_| own(IDLE));
        assert!(refused.contains("does not accept the format"), "{refused}");
    }

    #[test]
    fn devices_that_browsers_leave_out() {
        let is_ambiguous = |caps| is_ambiguous(&Capability::fake("v4l2 loopback", caps, 0));
        assert!(is_ambiguous(IDLE | WRITTEN));
        assert!(!is_ambiguous(WRITTEN));
    }

    #[test]
    fn missing_devices_and_files_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("video7");
        let missing = Loopback::open(&file, SIZE).err().unwrap();
        assert!(format!("{missing:#}").contains("does not exist"));
        std::fs::write(&file, "precious").unwrap();
        let refused = Loopback::open(&file, SIZE).err().unwrap();
        assert!(format!("{refused:#}").contains("not a video device"));
        assert_eq!(std::fs::read(&file).unwrap(), b"precious");
    }
}
