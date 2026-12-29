//! PipeWire's binary format for parameters, as far as a video source needs it. The constants are from the headers in
//! /usr/include/spa-0.2/spa; they are part of the protocol and do not change.

pub const PARAM_ENUM_FORMAT: u32 = 3;
pub const PARAM_FORMAT: u32 = 4;
const PARAM_BUFFERS: u32 = 5;
const PARAM_META: u32 = 6;

const OBJECT_FORMAT: u32 = 0x40003;
const OBJECT_BUFFERS: u32 = 0x40004;
const OBJECT_META: u32 = 0x40005;

const TYPE_ID: u32 = 3;
const TYPE_INT: u32 = 4;
const TYPE_RECTANGLE: u32 = 10;
const TYPE_FRACTION: u32 = 11;
const TYPE_OBJECT: u32 = 15;
const TYPE_CHOICE: u32 = 19;

const CHOICE_RANGE: u32 = 1;
const CHOICE_FLAGS: u32 = 4;

const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const VIDEO_FORMAT: u32 = 0x20001;
const VIDEO_SIZE: u32 = 0x20003;
const VIDEO_FRAMERATE: u32 = 0x20004;
const VIDEO_COLOR_RANGE: u32 = 0x2000c;
const VIDEO_COLOR_MATRIX: u32 = 0x2000d;

pub const META_HEADER: u32 = 1;
/// Bytes of `struct spa_meta_header`.
pub const META_HEADER_SIZE: usize = 32;

/// How a program that uses the virtual camera gets the pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// What `compose` works with: no conversion.
    Bgrx,
    /// What browsers and meeting programs expect from a webcam.
    Yuy2,
}

impl Pixels {
    pub const ALL: [Self; 2] = [Self::Bgrx, Self::Yuy2];

    const fn id(self) -> u32 {
        match self {
            Self::Bgrx => 8,
            Self::Yuy2 => 4,
        }
    }

    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgrx => 4,
            Self::Yuy2 => 2,
        }
    }
}

enum Value {
    Id(u32),
    Int(i32),
    /// Default, minimum, maximum.
    IntRange([i32; 3]),
    IntFlags(i32),
    Rectangle(u32, u32),
    Fraction(u32, u32),
}

/// A parameter, aligned as PipeWire requires.
pub struct Pod(Vec<u64>);

impl Pod {
    pub fn as_ptr(&self) -> *const u64 {
        self.0.as_ptr()
    }

    #[cfg(test)]
    fn bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    fn object(kind: u32, id: u32, properties: &[(u32, Value)]) -> Self {
        let mut body = Vec::new();
        push(&mut body, &[kind, id]);
        for (key, value) in properties {
            push(&mut body, &[*key, 0]);
            match *value {
                Value::Id(v) => push(&mut body, &[4, TYPE_ID, v]),
                Value::Int(v) => push(&mut body, &[4, TYPE_INT, v as u32]),
                Value::Rectangle(w, h) => push(&mut body, &[8, TYPE_RECTANGLE, w, h]),
                Value::Fraction(n, d) => push(&mut body, &[8, TYPE_FRACTION, n, d]),
                Value::IntRange(v) => {
                    push(&mut body, &[28, TYPE_CHOICE, CHOICE_RANGE, 0, 4, TYPE_INT]);
                    push(&mut body, &v.map(|v| v as u32));
                }
                Value::IntFlags(v) => {
                    push(&mut body, &[20, TYPE_CHOICE, CHOICE_FLAGS, 0, 4, TYPE_INT]);
                    push(&mut body, &[v as u32]);
                }
            }
            // Everything starts at a multiple of 8 bytes.
            if body.len() % 2 != 0 {
                push(&mut body, &[0]);
            }
        }
        let mut words = vec![body.len() as u32 * 4, TYPE_OBJECT];
        words.append(&mut body);
        let pair = |w: &[u32]| {
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&w[0].to_ne_bytes());
            bytes[4..].copy_from_slice(&w[1].to_ne_bytes());
            u64::from_ne_bytes(bytes)
        };
        Self(words.chunks_exact(2).map(pair).collect())
    }

    /// Offers pictures of exactly this kind.
    pub fn format(pixels: Pixels, width: u32, height: u32, fps: u32) -> Self {
        const VIDEO: u32 = 2;
        const RAW: u32 = 1;
        const RANGE_16_235: u32 = 2;
        const MATRIX_BT601: u32 = 4;
        let mut properties = vec![
            (MEDIA_TYPE, Value::Id(VIDEO)),
            (MEDIA_SUBTYPE, Value::Id(RAW)),
            (VIDEO_FORMAT, Value::Id(pixels.id())),
            (VIDEO_SIZE, Value::Rectangle(width, height)),
            (VIDEO_FRAMERATE, Value::Fraction(fps, 1)),
        ];
        if pixels == Pixels::Yuy2 {
            properties.push((VIDEO_COLOR_RANGE, Value::Id(RANGE_16_235)));
            properties.push((VIDEO_COLOR_MATRIX, Value::Id(MATRIX_BT601)));
        }
        Self::object(OBJECT_FORMAT, PARAM_ENUM_FORMAT, &properties)
    }

    /// Asks for few buffers: each one that waits is a picture of delay.
    pub fn buffers(size: usize, stride: usize) -> Self {
        const MEMORY: i32 = 1 << 1;
        const SHARED_MEMORY: i32 = 1 << 2;
        let properties = [
            (1, Value::IntRange([4, 2, 8])),
            (2, Value::Int(1)),
            (3, Value::Int(size as i32)),
            (4, Value::Int(stride as i32)),
            (6, Value::IntFlags(MEMORY | SHARED_MEMORY)),
        ];
        Self::object(OBJECT_BUFFERS, PARAM_BUFFERS, &properties)
    }

    /// Asks for room for a timestamp in each buffer.
    pub fn header() -> Self {
        let properties = [
            (1, Value::Id(META_HEADER)),
            (2, Value::Int(META_HEADER_SIZE as i32)),
        ];
        Self::object(OBJECT_META, PARAM_META, &properties)
    }
}

fn push(body: &mut Vec<u32>, words: &[u32]) {
    body.extend_from_slice(words);
}

/// What the other side chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub pixels: Pixels,
    pub width: u32,
    pub height: u32,
}

/// Reads a format parameter. `None`: it is not one of those offered.
pub fn parse_format(pod: &[u8]) -> Option<Chosen> {
    let word = |bytes: &[u8], at: usize| {
        let bytes = bytes.get(at * 4..at * 4 + 4)?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?))
    };
    let body = pod.get(8..8 + word(pod, 0)? as usize)?;
    if word(pod, 1)? != TYPE_OBJECT || word(body, 0)? != OBJECT_FORMAT {
        return None;
    }
    let (mut pixels, mut size) = (None, None);
    let mut rest = &body[8..];
    while rest.len() >= 16 {
        let key = word(rest, 0)?;
        let length = word(rest, 2)? as usize;
        let mut kind = word(rest, 3)?;
        let mut value = rest.get(16..16usize.checked_add(length)?)?;
        if kind == TYPE_CHOICE {
            // Kind of choice, flags, size and type of the values, and the values. The first one is the default.
            kind = word(value, 3)?;
            value = value.get(16..)?;
        }
        match (key, kind) {
            (VIDEO_FORMAT, TYPE_ID) => {
                let id = word(value, 0)?;
                pixels = Pixels::ALL.into_iter().find(|p| p.id() == id);
            }
            (VIDEO_SIZE, TYPE_RECTANGLE) => size = Some((word(value, 0)?, word(value, 1)?)),
            _ => {}
        }
        rest = rest
            .get(16 + length.next_multiple_of(8)..)
            .unwrap_or_default();
    }
    let (width, height) = size?;
    Some(Chosen {
        pixels: pixels?,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(pod: &Pod) -> String {
        pod.bytes().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The expected bytes are from spa_pod_builder_add_object() of PipeWire 1.6.
    #[test]
    #[cfg(target_endian = "little")]
    fn parameters_are_built_like_pipewire_does() {
        let properties = [
            (MEDIA_TYPE, Value::Id(2)),
            (MEDIA_SUBTYPE, Value::Id(1)),
            (VIDEO_FORMAT, Value::Id(Pixels::Yuy2.id())),
            (VIDEO_SIZE, Value::Rectangle(1280, 720)),
            (VIDEO_FRAMERATE, Value::Fraction(30, 1)),
        ];
        let format = Pod::object(OBJECT_FORMAT, PARAM_ENUM_FORMAT, &properties);
        assert_eq!(
            hex(&format),
            "800000000f0000000300040003000000\
             0100000000000000040000000300000002000000000000000200000000000000\
             0400000003000000010000000000000001000200000000000400000003000000\
             04000000000000000300020000000000080000000a00000000050000d0020000\
             0400020000000000080000000b0000001e00000001000000"
        );
        assert_eq!(
            hex(&Pod::buffers(1_843_200, 2560)),
            "a80000000f00000004000400050000000100000000000000\
             1c00000013000000010000000000000004000000040000000400000002000000\
             0800000000000000020000000000000004000000040000000100000000000000\
             0300000000000000040000000400000000201c00000000000400000000000000\
             0400000004000000000a00000000000006000000000000001400000013000000\
             040000000000000004000000040000000600000000000000"
        );
    }

    #[test]
    fn formats_survive_the_round_trip() {
        for pixels in Pixels::ALL {
            let pod = Pod::format(pixels, 1920, 1080, 60).bytes();
            let chosen = parse_format(&pod).unwrap();
            assert_eq!(
                (chosen.pixels, chosen.width, chosen.height),
                (pixels, 1920, 1080)
            );
            // Cut off anywhere: no format, and no panic.
            for end in 0..pod.len() {
                assert_eq!(parse_format(&pod[..end]), None);
            }
        }
        assert_eq!(parse_format(&Pod::header().bytes()), None);
    }

    #[test]
    fn a_choice_counts_as_its_default() {
        // A rectangle in a choice without alternatives, which some servers send.
        let words = [
            72u32,
            TYPE_OBJECT,
            OBJECT_FORMAT,
            PARAM_FORMAT,
            VIDEO_FORMAT,
            0,
            4,
            TYPE_ID,
            8,
            0,
            VIDEO_SIZE,
            0,
            24,
            TYPE_CHOICE,
            0,
            0,
            8,
            TYPE_RECTANGLE,
            640,
            480,
        ];
        let pod: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let expected = Chosen {
            pixels: Pixels::Bgrx,
            width: 640,
            height: 480,
        };
        assert_eq!(parse_format(&pod), Some(expected));
    }
}
