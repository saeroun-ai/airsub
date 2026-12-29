//! Pictures of a running airsub for the Media Foundation source, across Windows sessions. See [`crate::bridge`].

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, SetLastError,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, SECURITY_ANONYMOUS,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, PAGE_READWRITE};
use windows::Win32::System::Pipes::GetNamedPipeServerSessionId;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::CreateEventW;
use windows::core::{HSTRING, Owned, Result};

use crate::bridge::system::{Pipe, Security, View, owner, random};
use crate::bridge::{Endpoint, Offer, PIPE_RIGHTS};
use crate::protocol::{Picture, Reader, Status};

/// airsub answers right away, or it hangs.
const PATIENCE: Duration = Duration::from_millis(300);

pub struct BridgeClient {
    reader: Reader,
    events: [Owned<HANDLE>; 2],
    /// Breaks when airsub ends, which in turn hears of our end by it.
    pipe: Pipe,
    /// What `reader` points to.
    _view: View,
}

// SAFETY: memory and handles belong to the process, not to a thread.
unsafe impl Send for BridgeClient {}

impl BridgeClient {
    /// None without a running airsub behind the endpoint. Takes a fraction of a second at most.
    pub fn open(endpoint: &Endpoint) -> Option<Self> {
        let end = Instant::now() + PATIENCE;
        let mut pipe = connect(endpoint)?;
        let made = Made::new(endpoint).ok()?;
        let message = made.offer.to_string();
        pipe.write(message.as_bytes());
        pipe.result_until(end)?;
        pipe.read();
        let len = pipe.result_until(end)?;
        if pipe.message(len) != message.as_bytes() {
            return None;
        }
        // SAFETY: the view is as long as that, and is unmapped after the reader's end.
        let reader = unsafe { Reader::new(made.view.as_ptr(), endpoint.shape.memory_len())? };
        // airsub has the memory open now, so nobody else needs to find it: the name disappears with `made.memory`.
        (reader.shape() == endpoint.shape).then_some(Self {
            reader,
            events: made.events,
            pipe,
            _view: made.view,
        })
    }

    pub fn read(&mut self, into: &mut Picture) -> Status {
        if !self.pipe.is_quiet() {
            return Status::Gone;
        }
        // SAFETY: always succeeds.
        self.reader.read(unsafe { GetTickCount64() }, into)
    }

    /// For the number in [`Status::Waiting`].
    pub fn event(&self, i: usize) -> HANDLE {
        *self.events[i]
    }
}

/// A connection to airsub itself: the pipe of another user or of another session is not good enough.
fn connect(endpoint: &Endpoint) -> Option<Pipe> {
    let mut session = 0;
    // SAFETY: the pointers are to locals that outlive the calls. Whoever has the pipe cannot act in our name.
    let pipe = unsafe {
        let pipe = Owned::new(
            CreateFileW(
                &HSTRING::from(endpoint.pipe_name()),
                PIPE_RIGHTS,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                None,
            )
            .ok()?,
        );
        GetNamedPipeServerSessionId(*pipe, &mut session).ok()?;
        pipe
    };
    if session != endpoint.session || owner(*pipe).ok()? != endpoint.sid {
        return None;
    }
    Pipe::new(pipe).ok()
}

/// The memory and the events for one connection, which only airsub's user can open.
struct Made {
    offer: Offer,
    events: [Owned<HANDLE>; 2],
    view: View,
    /// Keeps the name until airsub has found it.
    _memory: Owned<HANDLE>,
}

impl Made {
    fn new(endpoint: &Endpoint) -> Result<Self> {
        let offer = Offer { token: random()? };
        let len = endpoint.shape.memory_len();
        let rules = Security::new(&endpoint.memory_rules())?;
        // SAFETY: the pointers are to locals that outlive the calls, and the handles are ours.
        unsafe {
            let memory = new(|| {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    Some(&rules.attributes()),
                    PAGE_READWRITE,
                    0,
                    len as u32, // at most 4096 x 4096 x 4 x 3 bytes and a header
                    &HSTRING::from(offer.memory_name()),
                )
            })?;
            let view = View::new(*memory, FILE_MAP_READ, len)?;
            let rules = Security::new(&endpoint.event_rules())?;
            let event = |name: &String| {
                let name = HSTRING::from(name);
                new(|| CreateEventW(Some(&rules.attributes()), true, false, &name))
            };
            let [even, odd] = &offer.event_names();
            Ok(Self {
                events: [event(even)?, event(odd)?],
                offer,
                view,
                _memory: memory,
            })
        }
    }
}

/// Fails if something of that name exists already.
///
/// # Safety
/// `create` returns a handle that nobody else closes.
unsafe fn new(create: impl FnOnce() -> Result<HANDLE>) -> Result<Owned<HANDLE>> {
    // SAFETY: promised by the caller.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let handle = create()?;
        let is_old = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = Owned::new(handle);
        if is_old {
            return Err(ERROR_ALREADY_EXISTS.into());
        }
        Ok(handle)
    }
}

/// Both ends in one process, in the same session and as the same user. Without a camera and without an administrator.
#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::WaitForSingleObject;

    use super::*;
    use crate::protocol::Shape;
    use crate::publisher::Turn;
    use crate::server::Server;

    const SHAPE: Shape = Shape {
        width: 320,
        height: 180,
        fps: 30,
    };
    const SECONDS: Duration = Duration::from_secs(10);

    fn server() -> Server {
        Server::new(SHAPE).unwrap()
    }

    /// Whether there was anybody to draw for.
    fn show(server: &mut Server, value: u8) -> bool {
        let mut is_drawn = false;
        server
            .publish(|pixels, stride| {
                assert_eq!((pixels.len(), stride), (320 * 180 * 4, 320 * 4));
                pixels.fill(value);
                is_drawn = true;
                Ok(())
            })
            .unwrap();
        is_drawn
    }

    fn eventually(mut is_so: impl FnMut() -> bool) {
        let end = Instant::now() + SECONDS;
        while !is_so() {
            assert!(Instant::now() < end, "it does not happen");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn assert_picture(client: &mut BridgeClient, value: u8) {
        let mut picture = Picture::default();
        assert_eq!(client.read(&mut picture), Status::New);
        assert_eq!((picture.width, picture.height), (320, 180));
        assert!(picture.bytes().iter().all(|&b| b == value));
    }

    /// The answer of airsub, if there is one before it hangs up.
    fn say(server: &Server, message: &[u8]) -> Option<Vec<u8>> {
        let mut pipe = connect(server.endpoint()).unwrap();
        pipe.write(message);
        pipe.result_until(Instant::now() + SECONDS)?;
        pipe.read();
        let len = pipe.result_until(Instant::now() + SECONDS)?;
        Some(pipe.message(len).to_vec())
    }

    #[test]
    fn viewers_get_the_latest_picture_and_never_an_old_one() {
        let mut server = server();
        assert!(!show(&mut server, 1), "nobody is there");
        assert!(!server.is_awaited());
        let mut first = BridgeClient::open(server.endpoint()).unwrap();
        assert!(server.is_awaited());
        let mut picture = Picture::default();
        assert_eq!(first.read(&mut picture), Status::Waiting(1));
        for value in 2..=5 {
            assert!(show(&mut server, value));
        }
        assert!(!server.is_awaited());
        assert_picture(&mut first, 5);
        assert_eq!(first.read(&mut picture), Status::Waiting(1));

        let mut second = BridgeClient::open(server.endpoint()).unwrap();
        assert_eq!(second.read(&mut picture), Status::Waiting(1), "not 5");
        assert!(server.is_awaited());
        show(&mut server, 6);
        for client in [&mut first, &mut second] {
            assert_picture(client, 6);
        }
    }

    #[test]
    fn the_next_picture_wakes_up_another_thread() {
        let mut server = server();
        let mut client = BridgeClient::open(server.endpoint()).unwrap();
        let waiting = std::thread::spawn(move || {
            let mut picture = Picture::default();
            let Status::Waiting(i) = client.read(&mut picture) else {
                panic!("nothing was shown yet");
            };
            let woken_by = unsafe { WaitForSingleObject(client.event(i), 10_000) };
            assert_eq!(woken_by, WAIT_OBJECT_0);
            assert_picture(&mut client, 7);
        });
        std::thread::sleep(Duration::from_millis(50));
        show(&mut server, 7);
        waiting.join().unwrap();
    }

    #[test]
    fn pictures_end_with_airsub() {
        let mut server = server();
        let endpoint = server.endpoint().clone();
        let mut client = BridgeClient::open(&endpoint).unwrap();
        show(&mut server, 1);
        let mut picture = Picture::default();
        assert_eq!(client.read(&mut picture), Status::New);
        let Status::Waiting(i) = client.read(&mut picture) else {
            panic!("there is nothing new");
        };
        show(&mut server, 2);
        let ending = Instant::now();
        drop(server);
        assert!(ending.elapsed() < Duration::from_secs(1));
        assert_eq!(client.read(&mut picture), Status::Gone, "not even 2");
        let woken_by = unsafe { WaitForSingleObject(client.event(i), 0) };
        assert_eq!(woken_by, WAIT_OBJECT_0, "nobody waits in vain");
        assert!(BridgeClient::open(&endpoint).is_none());
    }

    #[test]
    fn airsub_notices_when_viewers_leave() {
        let mut server = server();
        // More than there are places at once.
        for _ in 0..20 {
            let mut client = None;
            eventually(|| {
                client = BridgeClient::open(server.endpoint());
                client.is_some()
            });
            assert!(show(&mut server, 1));
            drop(client);
        }
        eventually(|| !show(&mut server, 1));
    }

    #[test]
    fn the_pipe_of_somebody_else_is_refused() {
        let server = server();
        let endpoint = server.endpoint();
        let mut other_session = endpoint.clone();
        other_session.session += 1;
        let mut other_user = endpoint.clone();
        other_user.sid = "S-1-5-21-1-2-3-1001".into();
        let mut other_airsub = endpoint.clone();
        other_airsub.token ^= 1;
        for wrong in [other_session, other_user, other_airsub] {
            assert!(BridgeClient::open(&wrong).is_none(), "{wrong}");
        }
        assert!(BridgeClient::open(endpoint).is_some());
    }

    #[test]
    fn malformed_offers_are_refused() {
        let mut server = server();
        let good = Made::new(server.endpoint()).unwrap();
        let text = good.offer.to_string();
        assert_eq!(
            say(&server, text.as_bytes()).as_deref(),
            Some(text.as_bytes())
        );
        let nowhere = Offer { token: 1 }.to_string();
        let mut small = server.endpoint().clone();
        small.shape = Shape::new(64, 32, 30).unwrap();
        let small = Made::new(&small).unwrap();
        let small = small.offer.to_string();
        for bad in [
            "",
            "airsub-mf-0;",
            &text[1..],
            &text[..text.len() - 1],
            &format!("{text} "),
            &nowhere,
            &small,
        ] {
            assert_eq!(say(&server, bad.as_bytes()), None, "{bad}");
        }
        eventually(|| !show(&mut server, 1));
        assert!(BridgeClient::open(server.endpoint()).is_some());
    }

    #[test]
    fn silent_clients_hold_up_nobody() {
        let mut server = server();
        let mut client = BridgeClient::open(server.endpoint()).unwrap();
        let silent: Vec<_> = (0..7)
            .map(|_| connect(server.endpoint()).unwrap())
            .collect();
        assert!(connect(server.endpoint()).is_none(), "all places are taken");
        let started = Instant::now();
        for value in 1..=50 {
            show(&mut server, value);
            assert_picture(&mut client, value);
        }
        assert!(started.elapsed() < Duration::from_secs(2));
        eventually(|| silent.iter().all(|pipe| !pipe.is_quiet()));
        eventually(|| BridgeClient::open(server.endpoint()).is_some());
        show(&mut server, 99);
        assert_picture(&mut client, 99);
    }

    #[test]
    fn offers_are_not_made_twice() {
        let server = server();
        let made = Made::new(server.endpoint()).unwrap();
        let name = HSTRING::from(&made.offer.event_names()[0]);
        let again = unsafe { new(|| CreateEventW(None, true, false, &name)) };
        assert!(again.is_err());
    }

    #[test]
    fn one_airsub_per_session() {
        let stop = AtomicBool::new(false);
        let turn = Turn::take(&stop).unwrap();
        let error = Turn::take(&stop).err().unwrap().to_string();
        assert_eq!(
            error,
            "another airsub already provides \"AirSub Camera\"; stop that one first"
        );
        drop(turn);
        Turn::take(&stop).unwrap();
    }
}
