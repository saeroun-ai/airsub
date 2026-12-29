//! How airsub hands pictures to the "AirSub Camera" filter, which runs inside OBS, a browser or a meeting program: shared
//! memory with a header and three pictures.
//!
//! This file is also compiled into the filter (`native/windows`), for 32-bit programs too. Whoever changes the layout
//! must change [`VERSION`] and the names, so that a filter from another release sees no airsub instead of garbage.
//!
//! airsub is the only one that can write. Readers map the memory read-only, never wait for each other or hold airsub up,
//! and notice by the numbers around a picture that it was overwritten while they copied it. They trust nothing in the
//! memory: the size of the pictures is checked against the size of the memory once, and not read again.

use std::slice;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

/// What people see in the list of cameras.
pub const NAME: &str = "AirSub Camera";
/// The COM class of the filter.
pub const CLASS_ID: u128 = 0x3634ab49_a044_408e_b37f_b5914fc6d7b5;

pub const VERSION: u32 = 1;
/// `Local\`: only programs in the same Windows session find them. The tests do not disturb a running airsub.
pub const MEMORY_NAME: &str = if cfg!(test) {
    r"Local\AirSubCamera.test.pictures"
} else {
    r"Local\AirSubCamera.v1.pictures"
};
/// Set while the latest picture has an even or odd number.
pub const EVENT_NAMES: [&str; 2] = if cfg!(test) {
    [
        r"Local\AirSubCamera.test.even",
        r"Local\AirSubCamera.test.odd",
    ]
} else {
    [r"Local\AirSubCamera.v1.even", r"Local\AirSubCamera.v1.odd"]
};

const MAGIC: u32 = u32::from_le_bytes(*b"ASCm");
/// One is being read, one is the latest, one is being drawn.
const SLOTS: u64 = 3;
const PICTURES_AT: usize = 4096;

#[repr(C)]
struct Header {
    /// Written last when airsub starts.
    magic: AtomicU32,
    version: AtomicU32,
    width: AtomicU32,
    height: AtomicU32,
    fps: AtomicU32,
    /// 0 after a regular end.
    is_on: AtomicU32,
    /// Number of the latest picture, from 1.
    latest: AtomicU64,
    /// `GetTickCount64` of the latest picture. Reveals an airsub that crashed or hangs.
    tick: AtomicU64,
    /// Number of the picture in each slot, 0 while it is being drawn.
    numbers: [AtomicU64; SLOTS as usize],
}

const _: () = assert!(size_of::<Header>() == 64 && size_of::<Header>() <= PICTURES_AT);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Shape {
    pub fn new(width: u32, height: u32, fps: u32) -> Option<Self> {
        let is_valid = (16..=4096).contains(&width)
            && (16..=4096).contains(&height)
            && (1..=240).contains(&fps)
            && width.is_multiple_of(2)
            && height.is_multiple_of(2);
        is_valid.then_some(Self { width, height, fps })
    }

    /// Bytes per row.
    pub fn stride(self) -> usize {
        self.width as usize * 4
    }

    fn picture_len(self) -> usize {
        self.stride() * self.height as usize
    }

    pub fn memory_len(self) -> usize {
        PICTURES_AT + self.picture_len() * SLOTS as usize
    }

    /// Without a new picture for this many milliseconds, airsub is considered gone.
    pub fn patience(self) -> u64 {
        (3000 / u64::from(self.fps)).max(1000)
    }

    fn slot_at(self, number: u64) -> usize {
        PICTURES_AT + (number % SLOTS) as usize * self.picture_len()
    }
}

/// airsub's end.
pub struct Writer {
    memory: *mut u8,
    shape: Shape,
    number: u64,
}

// Only the filter's own tests use both ends.
#[allow(dead_code)]
impl Writer {
    /// # Safety
    /// `memory` is aligned to 8 bytes, has `shape.memory_len()` bytes, outlives the writer, and nobody else writes to it.
    pub unsafe fn new(memory: *mut u8, shape: Shape, now: u64) -> Self {
        let writer = Self {
            memory,
            shape,
            number: 0,
        };
        let header = writer.header();
        header.version.store(VERSION, Ordering::Relaxed);
        header.width.store(shape.width, Ordering::Relaxed);
        header.height.store(shape.height, Ordering::Relaxed);
        header.fps.store(shape.fps, Ordering::Relaxed);
        header.tick.store(now, Ordering::Relaxed);
        header.is_on.store(1, Ordering::Relaxed);
        header.magic.store(MAGIC, Ordering::Release);
        writer
    }

    fn header(&self) -> &Header {
        // SAFETY: promised to `new`.
        unsafe { &*self.memory.cast() }
    }

    /// Has `draw` fill the next picture: blue, green, red, alpha from the top left, without gaps between the rows. It still
    /// holds an older picture. Returns the number of the new one, which nobody sees before [`Self::publish`].
    pub fn draw(&mut self, draw: impl FnOnce(&mut [u8])) -> u64 {
        let number = self.number + 1;
        let slot = &self.header().numbers[(number % SLOTS) as usize];
        slot.store(0, Ordering::Relaxed);
        fence(Ordering::Release);
        // SAFETY: inside the memory, and this is the only writer. Readers in other programs use atomic operations and throw
        // away what they read during this.
        draw(unsafe {
            slice::from_raw_parts_mut(
                self.memory.add(self.shape.slot_at(number)),
                self.shape.picture_len(),
            )
        });
        number
    }

    pub fn publish(&mut self, number: u64, now: u64) {
        let header = self.header();
        header.numbers[(number % SLOTS) as usize].store(number, Ordering::Release);
        header.tick.store(now, Ordering::Release);
        header.latest.store(number, Ordering::Release);
        self.number = number;
    }

    /// Tells the readers right away that no more pictures follow.
    pub fn end(&self) {
        self.header().is_on.store(0, Ordering::Release);
    }
}

/// A copy of a picture.
#[derive(Default)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Pairs of pixels. Copying eight bytes at a time takes half as long as copying four.
    pixels: Vec<u64>,
}

#[allow(dead_code)]
impl Picture {
    /// Blue, green, red, alpha from the top left, without gaps between the rows.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: any bytes are valid u8, and there are eight in every u64.
        unsafe { slice::from_raw_parts(self.pixels.as_ptr().cast(), self.pixels.len() * 8) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Status {
    New,
    /// Nothing new. The next picture sets this one of [`EVENT_NAMES`].
    Waiting(usize),
    /// airsub ended, crashed or hangs. This memory will not be used again unless it was only a hang.
    Gone,
}

/// The filter's end.
pub struct Reader {
    memory: *const u8,
    shape: Shape,
    seen: u64,
}

#[allow(dead_code)]
impl Reader {
    /// None if there is no airsub of this version behind the memory.
    ///
    /// # Safety
    /// `memory` is aligned to 8 bytes, has `len` readable bytes and outlives the reader. The contents do not matter.
    pub unsafe fn new(memory: *const u8, len: usize) -> Option<Self> {
        if len < PICTURES_AT {
            return None;
        }
        // SAFETY: large enough, and atomics may change at any time.
        let header: &Header = unsafe { &*memory.cast() };
        if header.magic.load(Ordering::Acquire) != MAGIC
            || header.version.load(Ordering::Relaxed) != VERSION
        {
            return None;
        }
        let shape = Shape::new(
            header.width.load(Ordering::Relaxed),
            header.height.load(Ordering::Relaxed),
            header.fps.load(Ordering::Relaxed),
        )?;
        (shape.memory_len() <= len).then_some(Self {
            memory,
            shape,
            seen: 0,
        })
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    /// Copies the latest picture unless it was the last one to be copied. `now` is `GetTickCount64`.
    pub fn read(&mut self, now: u64, into: &mut Picture) -> Status {
        // SAFETY: checked in `new`.
        let header: &Header = unsafe { &*self.memory.cast() };
        // A picture is only overwritten during the copy if this program was held up for at least a whole frame.
        for _ in 0..SLOTS {
            let tick = header.tick.load(Ordering::Acquire);
            if header.is_on.load(Ordering::Acquire) != 1
                || now.abs_diff(tick) > self.shape.patience()
            {
                return Status::Gone;
            }
            let latest = header.latest.load(Ordering::Acquire);
            if latest == self.seen || latest == 0 {
                break;
            }
            let number = &header.numbers[(latest % SLOTS) as usize];
            if number.load(Ordering::Acquire) != latest {
                continue;
            }
            let len = self.shape.picture_len() / 8;
            // SAFETY: inside the memory that `new` checked, and aligned: the sides are even, so a picture is a multiple of
            // 16 bytes. Atomic, because airsub may start to overwrite it.
            let from = unsafe {
                let at = self.memory.add(self.shape.slot_at(latest));
                slice::from_raw_parts(at.cast::<AtomicU64>(), len)
            };
            into.width = self.shape.width as usize;
            into.height = self.shape.height as usize;
            into.pixels.resize(len, 0);
            for (to, from) in into.pixels.iter_mut().zip(from) {
                *to = from.load(Ordering::Relaxed);
            }
            fence(Ordering::Acquire);
            if number.load(Ordering::Relaxed) == latest {
                self.seen = latest;
                return Status::New;
            }
        }
        Status::Waiting((self.seen.wrapping_add(1) % 2) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    const SHAPE: Shape = Shape {
        width: 64,
        height: 32,
        fps: 30,
    };

    struct Memory(Vec<u64>);

    impl Memory {
        fn new() -> Self {
            Self(vec![0; SHAPE.memory_len().div_ceil(8)])
        }

        fn writer(&mut self, now: u64) -> Writer {
            unsafe { Writer::new(self.0.as_mut_ptr().cast(), SHAPE, now) }
        }

        fn reader(&self) -> Option<Reader> {
            unsafe { Reader::new(self.0.as_ptr().cast(), self.0.len() * 8) }
        }
    }

    fn publish(writer: &mut Writer, value: u8, now: u64) {
        let number = writer.draw(|pixels| pixels.fill(value));
        writer.publish(number, now);
    }

    #[test]
    fn every_reader_gets_the_latest_picture_once() {
        let mut memory = Memory::new();
        assert!(memory.reader().is_none(), "no airsub yet");
        let mut writer = memory.writer(100);
        let mut readers = [memory.reader().unwrap(), memory.reader().unwrap()];
        let mut picture = Picture::default();
        assert_eq!(readers[0].read(100, &mut picture), Status::Waiting(1));

        for value in 1..=5 {
            publish(&mut writer, value, 100);
        }
        for reader in &mut readers {
            assert_eq!(reader.shape(), SHAPE);
            assert_eq!(reader.read(110, &mut picture), Status::New);
            assert_eq!((picture.width, picture.height), (64, 32));
            assert_eq!(picture.bytes().len(), 64 * 32 * 4);
            assert!(picture.bytes().iter().all(|&b| b == 5));
            // The sixth.
            assert_eq!(reader.read(110, &mut picture), Status::Waiting(0));
        }
        // An unfinished picture is invisible.
        writer.draw(|pixels| pixels.fill(6));
        assert_eq!(readers[0].read(110, &mut picture), Status::Waiting(0));
        assert!(picture.bytes().iter().all(|&b| b == 5));
    }

    #[test]
    fn no_pictures_of_an_airsub_that_ended_or_hangs() {
        let mut memory = Memory::new();
        let mut writer = memory.writer(5000);
        publish(&mut writer, 1, 5000);
        let mut picture = Picture::default();
        let mut read = |now| memory.reader().unwrap().read(now, &mut picture);
        assert_eq!(read(6000), Status::New);
        assert_eq!(read(6001), Status::Gone);
        assert_eq!(read(3999), Status::Gone, "a time in the future is nonsense");
        writer.end();
        assert_eq!(read(5000), Status::Gone);
    }

    #[test]
    fn slow_cameras_get_more_patience() {
        assert_eq!(Shape::new(640, 480, 60).unwrap().patience(), 1000);
        assert_eq!(Shape::new(640, 480, 1).unwrap().patience(), 3000);
    }

    #[test]
    fn nonsense_in_the_memory_is_refused() {
        type Spoil = fn(&Header);
        let cases: [Spoil; 7] = [
            |h| h.magic.store(0, Ordering::Relaxed),
            |h| h.version.store(VERSION + 1, Ordering::Relaxed),
            |h| h.width.store(0, Ordering::Relaxed),
            |h| h.width.store(65, Ordering::Relaxed),
            |h| h.width.store(u32::MAX - 1, Ordering::Relaxed),
            |h| h.height.store(34, Ordering::Relaxed), // more than there is room for
            |h| h.fps.store(0, Ordering::Relaxed),
        ];
        for (i, spoil) in cases.iter().enumerate() {
            let mut memory = Memory::new();
            let writer = memory.writer(0);
            assert!(memory.reader().is_some());
            spoil(writer.header());
            assert!(memory.reader().is_none(), "{i}");
        }
        let memory = Memory::new();
        assert!(unsafe { Reader::new(memory.0.as_ptr().cast(), 100) }.is_none());
    }

    #[test]
    fn a_size_that_changes_later_does_not_matter() {
        let mut memory = Memory::new();
        let mut writer = memory.writer(0);
        let mut reader = memory.reader().unwrap();
        writer.header().width.store(4096, Ordering::Relaxed);
        publish(&mut writer, 1, 0);
        // A number whose slot holds something else.
        let mut picture = Picture::default();
        writer.header().latest.store(u64::MAX, Ordering::Relaxed);
        assert_eq!(reader.read(0, &mut picture), Status::Waiting(1));
        writer.header().latest.store(1, Ordering::Relaxed);
        assert_eq!(reader.read(0, &mut picture), Status::New);
        assert_eq!(picture.width, 64);
    }

    #[test]
    fn pictures_are_never_mixed() {
        let mut memory = Memory::new();
        let mut writer = memory.writer(0);
        let readers = [memory.reader().unwrap(), memory.reader().unwrap()].map(SendReader);
        let is_done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for reader in readers {
                let is_done = &is_done;
                scope.spawn(move || {
                    let SendReader(mut reader) = { reader };
                    let mut picture = Picture::default();
                    let mut count = 0;
                    while !is_done.load(Ordering::Relaxed) || count == 0 {
                        if reader.read(0, &mut picture) == Status::New {
                            let bytes = picture.bytes();
                            assert!(bytes.iter().all(|b| *b == bytes[0]));
                            count += 1;
                        }
                    }
                });
            }
            for i in 0..20_000u32 {
                publish(&mut writer, i as u8, 0);
            }
            is_done.store(true, Ordering::Relaxed);
        });
    }

    struct SendReader(Reader);
    // SAFETY: the memory outlives the scope of the threads.
    unsafe impl Send for SendReader {}
}
