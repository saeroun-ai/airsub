//! How airsub and the Media Foundation camera of Windows 11 find each other. Also compiled into `native/windows`.
//!
//! The camera source does not run inside the program that shows the camera, but in the Windows Camera Frame Server: a
//! service in session 0, as Local Service. It sees neither the `Local\` names of airsub's session nor what only airsub's
//! user can open. So airsub gives the virtual camera an [`Endpoint`], as the attribute [`ENDPOINT_KEY`], which Windows
//! hands on to the source.
//!
//! The source connects to the pipe of the endpoint and checks who is at the other end. It then makes the shared memory of
//! [`super::protocol`] itself, because only services may give names to memory that other sessions see, and sends an
//! [`Offer`]. airsub opens the memory, starts to write and sends the offer back. After that the pipe is silent, and breaks
//! when either of them ends.

use std::fmt;

use super::protocol::Shape;

/// The COM class of the Media Foundation source. Another one than that of the DirectShow filter.
pub const MF_CLASS_ID: u128 = 0xef0ebbdd_1f8c_45ff_ac84_5f1f2a4164e5;
/// The string attribute with the [`Endpoint`], on `IMFVirtualCamera` and thus on the source's `IMFActivate`.
pub const ENDPOINT_KEY: u128 = 0xc1ceff60_cabf_455b_9caa_c1897ed6ddb2;

/// Changes with everything that both ends have to agree on, so that a source of another release refuses to start.
const VERSION: &str = "airsub-mf-1";
/// `Global\`: the source is in another session. The tests lack the privilege for that.
const SCOPE: &str = if cfg!(test) { "Local" } else { "Global" };

/// Longer messages are refused.
pub const MESSAGE_LEN: usize = 64;
/// What the source may do with the pipe: read and write data and attributes, read the owner, wait. Not
/// `FILE_CREATE_PIPE_INSTANCE`, which would let it pose as airsub, and which is part of `FILE_GENERIC_WRITE`.
pub const PIPE_RIGHTS: u32 = 0x0012_0083;

#[cfg(windows)]
#[allow(dead_code)] // Neither end uses all of it.
#[path = "system.rs"]
pub mod system;

/// Where one running airsub offers its pictures. Not a secret that protects anything by itself: the pipe checks who
/// connects, and the source checks whose pipe it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Random, new for every start.
    pub token: u128,
    /// The Windows session that airsub runs in.
    pub session: u32,
    /// The user who runs airsub, such as `S-1-5-21-1-2-3-1001`.
    pub sid: String,
    /// The pictures that airsub sends for as long as it runs.
    pub shape: Shape,
}

#[allow(dead_code)]
impl Endpoint {
    /// The named pipe, which unlike most names is the same in all sessions.
    pub fn pipe_name(&self) -> String {
        format!(r"\\.\pipe\{VERSION}-{:032x}", self.token)
    }

    /// The security descriptor of the pipe: airsub's user, Local Service and Windows itself, nobody else. The service that
    /// watches over the Frame Server may load the source as well, and runs as Windows itself, which nothing is safe from.
    pub fn pipe_rules(&self) -> String {
        let sid = &self.sid;
        let rights = PIPE_RIGHTS;
        format!("O:{sid}D:P(A;;GA;;;{sid})(A;;{rights:#x};;;LS)(A;;{rights:#x};;;SY)")
    }

    /// The security descriptor of the memory: airsub may map it for reading and writing.
    pub fn memory_rules(&self) -> String {
        self.source_rules(0x6)
    }

    /// The security descriptor of the events: airsub may set and reset them.
    pub fn event_rules(&self) -> String {
        self.source_rules(0x2)
    }

    /// The label is that of ordinary programs, which could not write to what a service makes otherwise.
    fn source_rules(&self, rights: u32) -> String {
        let sid = &self.sid;
        format!("D:P(A;;GA;;;LS)(A;;{rights:#x};;;{sid})S:(ML;;NW;;;ME)")
    }

    /// None for anything but what [`fmt::Display`] writes.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(';');
        let mut next = || parts.next();
        if next()? != VERSION {
            return None;
        }
        let endpoint = Self {
            token: u128::from_str_radix(next()?, 16).ok()?,
            session: next()?.parse().ok()?,
            sid: next().filter(|sid| is_sid(sid))?.into(),
            shape: Shape::new(
                next()?.parse().ok()?,
                next()?.parse().ok()?,
                next()?.parse().ok()?,
            )?,
        };
        (endpoint.to_string() == text).then_some(endpoint)
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            token,
            session,
            sid,
            shape,
        } = self;
        let Shape { width, height, fps } = shape;
        write!(
            f,
            "{VERSION};{token:032x};{session};{sid};{width};{height};{fps}"
        )
    }
}

/// The names of the memory and the events that one source made. Only the random part is sent, so that nobody can make airsub
/// open anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub token: u128,
}

#[allow(dead_code)]
impl Offer {
    pub fn memory_name(&self) -> String {
        self.name("pictures")
    }

    /// Set while the latest picture has an even or odd number.
    pub fn event_names(&self) -> [String; 2] {
        ["even", "odd"].map(|what| self.name(what))
    }

    fn name(&self, what: &str) -> String {
        format!(r"{SCOPE}\{VERSION}-{:032x}.{what}", self.token)
    }

    /// None for anything but what [`fmt::Display`] writes.
    pub fn parse(message: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(message).ok()?;
        let token = text.strip_prefix(VERSION)?.strip_prefix(';')?;
        let offer = Self {
            token: u128::from_str_radix(token, 16).ok()?,
        };
        (offer.to_string() == text).then_some(offer)
    }
}

impl fmt::Display for Offer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{VERSION};{:032x}", self.token)
    }
}

/// Whether the text can go into a security descriptor: nothing but a SID.
fn is_sid(text: &str) -> bool {
    text.len() <= 184
        && text.strip_prefix("S-1-").is_some_and(|rest| {
            rest.split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> Endpoint {
        Endpoint {
            token: 0xab,
            session: 2,
            sid: "S-1-5-21-1-2-3-1001".into(),
            shape: Shape::new(1280, 720, 30).unwrap(),
        }
    }

    #[test]
    fn endpoints_survive_the_way_to_the_source() {
        let endpoint = endpoint();
        let text = endpoint.to_string();
        assert_eq!(Endpoint::parse(&text), Some(endpoint.clone()));
        assert!(
            endpoint
                .pipe_name()
                .ends_with("-000000000000000000000000000000ab")
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let text = endpoint().to_string();
        for bad in [
            String::new(),
            format!("{text};"),
            format!(" {text}"),
            text.replace(VERSION, "airsub-mf-0"),
            text.replace("S-1-5-21-1-2-3-1001", "WD"),
            text.replace("-1001", ")(A;;GA;;;WD"),
            text.replace("-1001", "-"),
            text.replace("1280", "1281"),
            text.replace(";2;", ";+2;"),
            text.replace("000000ab", "ab"),
        ] {
            assert_eq!(Endpoint::parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn offers_have_one_form_only() {
        let offer = Offer { token: 0xcd };
        let text = offer.to_string();
        assert!(text.len() <= MESSAGE_LEN);
        assert_eq!(Offer::parse(text.as_bytes()), Some(offer));
        let names = [&[offer.memory_name()], offer.event_names().as_slice()].concat();
        for name in &names {
            assert!(name.starts_with(r"Local\airsub-mf-1-0000"), "{name}");
            assert_eq!(names.iter().filter(|n| *n == name).count(), 1);
        }
        for bad in [
            String::new(),
            VERSION.into(),
            format!("{text}0"),
            format!("{text}\0"),
            format!(" {text}"),
            text.replace(VERSION, "airsub-mf-0"),
            text.replace(";0", ";+"),
            text.replace("cd", "CD"),
            text.replace("cd", r"\x"),
            text.replace(";0", ";"),
        ] {
            assert_eq!(Offer::parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Offer::parse(&[0xff; 44]), None);
    }

    #[test]
    fn only_the_user_and_the_service_get_in() {
        let endpoint = endpoint();
        assert_eq!(
            endpoint.pipe_rules(),
            "O:S-1-5-21-1-2-3-1001D:P(A;;GA;;;S-1-5-21-1-2-3-1001)(A;;0x120083;;;LS)(A;;0x120083;;;SY)"
        );
        assert_eq!(PIPE_RIGHTS & 4, 0, "no further instances of the pipe");
        assert_eq!(
            endpoint.memory_rules(),
            "D:P(A;;GA;;;LS)(A;;0x6;;;S-1-5-21-1-2-3-1001)S:(ML;;NW;;;ME)"
        );
        assert_eq!(
            endpoint.event_rules(),
            "D:P(A;;GA;;;LS)(A;;0x2;;;S-1-5-21-1-2-3-1001)S:(ML;;NW;;;ME)"
        );
    }
}
