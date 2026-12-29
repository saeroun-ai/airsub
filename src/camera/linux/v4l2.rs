//! The part of the kernel's V4L2 interface that the camera needs, from linux/videodev2.h.

use std::ffi::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

/// The device number that the kernel reserves for V4L2.
const MAJOR: u32 = 81;

pub const CAPTURE: u32 = 1;
pub const OUTPUT: u32 = 2;
pub const MEMORY_MMAP: u32 = 1;
pub const FIELD_NONE: u32 = 1;
pub const BUFFER_ERROR: u32 = 0x40;

pub const CAP_CAPTURE: u32 = 0x1;
pub const CAP_OUTPUT: u32 = 0x2;
const CAP_READWRITE: u32 = 0x0100_0000;
const CAP_STREAMING: u32 = 0x0400_0000;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

/// Says that the fields of `PixFormat` after `private` are filled in.
pub const PRIVATE_MAGIC: u32 = 0xfeed_cafe;
pub const COLORSPACE_SMPTE170M: u32 = 1;
pub const COLORSPACE_REC709: u32 = 3;
pub const ENCODING_601: u32 = 1;
pub const ENCODING_709: u32 = 2;
pub const RANGE_FULL: u32 = 1;
pub const RANGE_LIMITED: u32 = 2;
pub const TRANSFER_709: u32 = 1;

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}
pub const YUYV: u32 = fourcc(b"YUYV");
pub const NV12: u32 = fourcc(b"NV12");
pub const YU12: u32 = fourcc(b"YU12");
pub const MJPG: u32 = fourcc(b"MJPG");
pub const JPEG: u32 = fourcc(b"JPEG");

pub fn fourcc_name(code: u32) -> String {
    let printable = |b: u8| if b.is_ascii_graphic() { b as char } else { '?' };
    code.to_le_bytes().map(printable).iter().collect()
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

impl Capability {
    /// What this device node can do, as opposed to its siblings of the same hardware.
    pub fn caps(&self) -> u32 {
        if self.capabilities & CAP_DEVICE_CAPS != 0 {
            self.device_caps
        } else {
            self.capabilities
        }
    }

    pub fn is_capture(&self) -> bool {
        self.caps() & (CAP_CAPTURE | CAP_STREAMING) == CAP_CAPTURE | CAP_STREAMING
    }

    pub fn is_output(&self) -> bool {
        self.caps() & (CAP_OUTPUT | CAP_READWRITE) == CAP_OUTPUT | CAP_READWRITE
    }

    /// Whether the device is one of the v4l2loopback module and not hardware.
    pub fn is_loopback(&self) -> bool {
        text(&self.driver) == "v4l2 loopback"
    }

    pub fn name(&self) -> String {
        text(&self.card)
    }

    pub fn driver(&self) -> String {
        text(&self.driver)
    }

    #[cfg(test)]
    pub fn fake(driver: &str, capabilities: u32, device_caps: u32) -> Self {
        let mut c: Self = zeroed();
        c.driver[..driver.len()].copy_from_slice(driver.as_bytes());
        c.capabilities = capabilities;
        c.device_caps = device_caps;
        c
    }

    #[cfg(test)]
    pub fn called(mut self, name: &str) -> Self {
        self.card[..name.len()].copy_from_slice(name.as_bytes());
        self
    }
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PixFormat {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub field: u32,
    pub bytesperline: u32,
    pub sizeimage: u32,
    pub colorspace: u32,
    pub private: u32,
    pub flags: u32,
    pub encoding: u32,
    pub quantization: u32,
    pub transfer: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union FormatBody {
    pix: PixFormat,
    raw: [u8; 200],
    /// The kernel's union has a member with pointers.
    align: *const (),
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Format {
    kind: u32,
    body: FormatBody,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RequestBuffers {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Timecode {
    kind: u32,
    flags: u32,
    fields: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
union BufferPlace {
    offset: u32,
    pointer: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    index: u32,
    kind: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    timestamp: libc::timeval,
    timecode: Timecode,
    sequence: u32,
    memory: u32,
    place: BufferPlace,
    length: u32,
    reserved: u32,
    request: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StreamParm {
    kind: u32,
    capability: u32,
    mode: u32,
    numerator: u32,
    denominator: u32,
    rest: [u8; 184],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FormatDescription {
    index: u32,
    kind: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameSize {
    index: u32,
    pixelformat: u32,
    kind: u32,
    /// Width and height, or the minimum, maximum and step of each.
    values: [u32; 6],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameInterval {
    index: u32,
    pixelformat: u32,
    width: u32,
    height: u32,
    kind: u32,
    /// A fraction of a second, or the minimum, maximum and step.
    values: [u32; 6],
    reserved: [u32; 2],
}

/// In `FrameSize` and `FrameInterval`: there is one entry for each choice.
const DISCRETE: u32 = 1;

// The size is part of the request number, so a mistake here would make every call fail.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Capability>() == 104);
    assert!(size_of::<PixFormat>() == 48);
    assert!(size_of::<Format>() == 208);
    assert!(size_of::<RequestBuffers>() == 20);
    assert!(size_of::<Buffer>() == 88);
    assert!(std::mem::offset_of!(Buffer, place) == 64);
    assert!(size_of::<StreamParm>() == 204);
    assert!(size_of::<FormatDescription>() == 64);
    assert!(size_of::<FrameSize>() == 44);
    assert!(size_of::<FrameInterval>() == 52);
};

const WRITE: u32 = 1;
const READ: u32 = 2;

const fn request<T>(direction: u32, number: u32) -> u32 {
    direction << 30 | (size_of::<T>() as u32) << 16 | (b'V' as u32) << 8 | number
}
const QUERYCAP: u32 = request::<Capability>(READ, 0);
const ENUM_FMT: u32 = request::<FormatDescription>(READ | WRITE, 2);
const S_FMT: u32 = request::<Format>(READ | WRITE, 5);
const REQBUFS: u32 = request::<RequestBuffers>(READ | WRITE, 8);
const QUERYBUF: u32 = request::<Buffer>(READ | WRITE, 9);
const QBUF: u32 = request::<Buffer>(READ | WRITE, 15);
const DQBUF: u32 = request::<Buffer>(READ | WRITE, 17);
const STREAMON: u32 = request::<c_int>(WRITE, 18);
const STREAMOFF: u32 = request::<c_int>(WRITE, 19);
const S_PARM: u32 = request::<StreamParm>(READ | WRITE, 22);
const ENUM_FRAMESIZES: u32 = request::<FrameSize>(READ | WRITE, 74);
const ENUM_FRAMEINTERVALS: u32 = request::<FrameInterval>(READ | WRITE, 75);

/// Plain C data of this module, for which zeros are valid.
trait Plain: Copy {}
impl Plain for Capability {}
impl Plain for PixFormat {}
impl Plain for Format {}
impl Plain for RequestBuffers {}
impl Plain for Buffer {}
impl Plain for StreamParm {}
impl Plain for FormatDescription {}
impl Plain for FrameSize {}
impl Plain for FrameInterval {}
impl Plain for c_int {}

fn zeroed<T: Plain>() -> T {
    // SAFETY: `Plain` types consist of integers, arrays of them, and unions.
    unsafe { std::mem::zeroed() }
}

/// The widths and heights that a camera offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sizes {
    One(u32, u32),
    /// Minimum, maximum and step of the width, then of the height.
    Range([u32; 6]),
}

/// Pictures per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rates {
    One(f64),
    Range(f64, f64),
}

/// A picture in the driver's memory.
#[derive(Clone, Copy)]
pub struct Filled {
    pub index: u32,
    pub bytes: usize,
    pub is_broken: bool,
}

/// An open V4L2 device. Opening one does not turn a camera on.
pub struct Device {
    file: File,
    /// When it was opened. That of v4l2loopback changes: see [`Device::ask`].
    pub capability: Capability,
    /// Tells devices apart, however they were named.
    pub number: u64,
}

impl Device {
    /// Refuses everything that is not a video device, before opening it.
    pub fn open(path: &Path) -> io::Result<Self> {
        let not_video = || io::Error::new(io::ErrorKind::InvalidInput, "not a video device");
        let is_video = |m: &std::fs::Metadata| {
            m.file_type().is_char_device() && libc::major(m.rdev()) == MAJOR
        };
        if !is_video(&std::fs::metadata(path)?) {
            return Err(not_video());
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        // It may have been replaced in between.
        let metadata = file.metadata()?;
        if !is_video(&metadata) {
            return Err(not_video());
        }
        let mut device = Self {
            file,
            capability: zeroed(),
            number: metadata.rdev(),
        };
        device.capability = device.ask()?;
        Ok(device)
    }

    /// A stand-in that takes no requests.
    #[cfg(test)]
    pub fn fake(capability: Capability) -> Self {
        Self {
            file: File::open("/dev/null").unwrap(),
            capability,
            number: 0,
        }
    }

    /// What the device can do at the moment.
    pub fn ask(&self) -> io::Result<Capability> {
        self.query(QUERYCAP, zeroed())
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    /// Passes `value` to the driver and returns what the driver makes of it.
    fn query<T: Plain>(&self, request: u32, mut value: T) -> io::Result<T> {
        loop {
            // SAFETY: the request number includes the size of T, which is the kernel's type for it.
            let result = unsafe { libc::ioctl(self.file.as_raw_fd(), request as _, &mut value) };
            if result >= 0 {
                return Ok(value);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    /// Asks for item 0, 1, ... until the driver has no more.
    fn enumerate<T: Plain>(&self, request: u32, item: impl Fn(u32) -> T) -> Vec<T> {
        // No device has that many. Protects from drivers that ignore the index.
        const LIMIT: u32 = 256;
        (0..LIMIT)
            .map_while(|index| self.query(request, item(index)).ok())
            .collect()
    }

    pub fn formats(&self) -> Vec<u32> {
        let item = |index| FormatDescription {
            index,
            kind: CAPTURE,
            ..zeroed()
        };
        let formats = self.enumerate(ENUM_FMT, item);
        formats.iter().map(|f| f.pixelformat).collect()
    }

    pub fn sizes(&self, pixelformat: u32) -> Vec<Sizes> {
        let item = |index| FrameSize {
            index,
            pixelformat,
            ..zeroed()
        };
        match self.enumerate(ENUM_FRAMESIZES, item).as_slice() {
            // There is only one entry then, whatever the index.
            [first, ..] if first.kind != DISCRETE => vec![Sizes::Range(first.values)],
            sizes => {
                let size = |s: &FrameSize| Sizes::One(s.values[0], s.values[1]);
                sizes.iter().map(size).collect()
            }
        }
    }

    pub fn rates(&self, pixelformat: u32, width: u32, height: u32) -> Vec<Rates> {
        let item = |index| FrameInterval {
            index,
            pixelformat,
            width,
            height,
            ..zeroed()
        };
        let rate = |numerator: u32, denominator: u32| {
            f64::from(denominator.max(1)) / f64::from(numerator.max(1))
        };
        match self.enumerate(ENUM_FRAMEINTERVALS, item).as_slice() {
            [first, ..] if first.kind != DISCRETE => {
                let v = first.values;
                // The longest interval is the lowest rate.
                vec![Rates::Range(rate(v[2], v[3]), rate(v[0], v[1]))]
            }
            rates => {
                let one = |r: &FrameInterval| Rates::One(rate(r.values[0], r.values[1]));
                rates.iter().map(one).collect()
            }
        }
    }

    /// The driver may choose something else, which is what this returns.
    pub fn set_format(&self, kind: u32, pix: PixFormat) -> io::Result<PixFormat> {
        let mut format = Format {
            kind,
            body: FormatBody { raw: [0; 200] },
        };
        format.body.pix = pix;
        let format = self.query(S_FMT, format)?;
        // SAFETY: all of the union is initialized, and any bits are valid integers.
        Ok(unsafe { format.body.pix })
    }

    /// Returns the rate that the driver chose, if it says so.
    pub fn set_rate(&self, kind: u32, fps: f64) -> io::Result<Option<f64>> {
        let parm = StreamParm {
            kind,
            numerator: 1000,
            denominator: (fps * 1000.0).round() as u32,
            capability: 0,
            mode: 0,
            rest: [0; 184],
        };
        let parm = self.query(S_PARM, parm)?;
        let is_known = parm.numerator > 0 && parm.denominator > 0;
        Ok(is_known.then(|| f64::from(parm.denominator) / f64::from(parm.numerator)))
    }

    /// Returns how many buffers there are now.
    pub fn request_buffers(&self, count: u32) -> io::Result<u32> {
        let request = RequestBuffers {
            count,
            kind: CAPTURE,
            memory: MEMORY_MMAP,
            ..zeroed()
        };
        Ok(self.query(REQBUFS, request)?.count)
    }

    fn buffer(index: u32) -> Buffer {
        Buffer {
            index,
            kind: CAPTURE,
            memory: MEMORY_MMAP,
            ..zeroed()
        }
    }

    pub fn map_buffer(&self, index: u32) -> io::Result<Mapping> {
        let buffer = self.query(QUERYBUF, Self::buffer(index))?;
        // SAFETY: the driver filled in the member that belongs to MEMORY_MMAP.
        let offset = unsafe { buffer.place.offset };
        Mapping::new(&self.file, offset, buffer.length as usize)
    }

    /// Hands the buffer to the driver, which writes to it from now on.
    pub fn queue(&self, index: u32) -> io::Result<()> {
        self.query(QBUF, Self::buffer(index)).map(|_| ())
    }

    /// Takes back the oldest buffer with a picture. `None`: there is none yet.
    pub fn dequeue(&self) -> io::Result<Option<Filled>> {
        match self.query(DQBUF, Self::buffer(0)) {
            Ok(b) => Ok(Some(Filled {
                index: b.index,
                bytes: b.bytesused as usize,
                is_broken: b.flags & BUFFER_ERROR != 0,
            })),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn start(&self) -> io::Result<()> {
        self.query(STREAMON, CAPTURE as c_int).map(|_| ())
    }

    pub fn stop(&self) -> io::Result<()> {
        self.query(STREAMOFF, CAPTURE as c_int).map(|_| ())
    }

    /// Waits for a picture. An unplugged camera is an error.
    pub fn wait(&self, timeout: Duration) -> io::Result<bool> {
        let mut fd = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: a zeroed timespec is valid; its fields differ between platforms.
        let mut time: libc::timespec = unsafe { std::mem::zeroed() };
        time.tv_sec = timeout.as_secs() as _;
        time.tv_nsec = timeout.subsec_nanos() as _;
        // SAFETY: one descriptor, and both pointers are valid during the call.
        let result = unsafe { libc::ppoll(&mut fd, 1, &time, std::ptr::null()) };
        if result < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => Ok(false),
                _ => Err(error),
            };
        }
        if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        Ok(fd.revents & libc::POLLIN != 0)
    }
}

/// Memory of the driver. Unmapped when dropped.
pub struct Mapping {
    start: *mut libc::c_void,
    length: usize,
}

impl Mapping {
    fn new(file: &File, offset: u32, length: usize) -> io::Result<Self> {
        // SAFETY: a new mapping at an address of the kernel's choice.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                offset as _,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { start, length })
    }

    /// # Safety
    /// The driver must not have the buffer as long as the slice is in use.
    pub unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: mapped for reading in this length until self is dropped.
        unsafe { std::slice::from_raw_parts(self.start.cast(), self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: exactly what mmap returned, and no slice outlives self.
        unsafe { libc::munmap(self.start, self.length) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the C compiler computes them from linux/videodev2.h on x86-64 and arm64.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn request_numbers_match_the_kernel_header() {
        let requests = [
            (QUERYCAP, 0x8068_5600),
            (ENUM_FMT, 0xc040_5602),
            (S_FMT, 0xc0d0_5605),
            (REQBUFS, 0xc014_5608),
            (QUERYBUF, 0xc058_5609),
            (QBUF, 0xc058_560f),
            (DQBUF, 0xc058_5611),
            (STREAMON, 0x4004_5612),
            (STREAMOFF, 0x4004_5613),
            (S_PARM, 0xc0cc_5616),
            (ENUM_FRAMESIZES, 0xc02c_564a),
            (ENUM_FRAMEINTERVALS, 0xc034_564b),
        ];
        for (ours, kernel) in requests {
            assert_eq!(ours, kernel, "{ours:#x} {kernel:#x}");
        }
    }

    #[test]
    fn capabilities_are_those_of_the_node() {
        // The metadata node of a webcam: the hardware can capture, this node cannot.
        let all = CAP_DEVICE_CAPS | CAP_CAPTURE | CAP_STREAMING;
        let metadata = Capability::fake("uvcvideo", all, CAP_STREAMING);
        assert!(!metadata.is_capture() && !metadata.is_loopback());
        let old = Capability::fake("uvcvideo", CAP_CAPTURE | CAP_STREAMING, 0);
        assert!(old.is_capture() && !old.is_output());
        let output = CAP_OUTPUT | CAP_READWRITE;
        let loopback = Capability::fake("v4l2 loopback", CAP_DEVICE_CAPS, output);
        assert!(loopback.is_loopback() && loopback.is_output() && !loopback.is_capture());
    }

    #[test]
    fn only_video_devices_are_opened() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("video0");
        std::fs::write(&file, "precious").unwrap();
        for path in [file.as_path(), directory.path(), Path::new("/dev/null")] {
            let error = Device::open(path).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path:?}");
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"precious");
    }

    #[test]
    fn names_of_formats() {
        assert_eq!(fourcc_name(YUYV), "YUYV");
        assert_eq!(fourcc_name(0x0100_4759), "YG??");
    }
}
