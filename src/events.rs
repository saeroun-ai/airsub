//! What the worker threads tell the overlay thread, and the bounded mailbox that carries it.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// A version of a sentence. Every edit of its text gets a new `rev`, so a translation can be matched to exactly the text
/// it was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SegmentKey {
    pub id: u64,
    pub rev: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub enum SubtitleEvent {
    /// New text of a sentence. An empty one that is not final takes the sentence off the screen.
    Source {
        key: SegmentKey,
        text: String,
        is_final: bool,
    },
    Translation {
        key: SegmentKey,
        text: String,
    },
}

/// Spoken text must not end up in logs or panic messages.
impl fmt::Debug for SubtitleEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, key, text) = match self {
            Self::Source {
                key,
                text,
                is_final: true,
            } => ("Final", key, text),
            Self::Source { key, text, .. } => ("Partial", key, text),
            Self::Translation { key, text } => ("Translation", key, text),
        };
        write!(f, "{kind}({}.{}, {} bytes)", key.id, key.rev, text.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    Subtitle(SubtitleEvent),
    /// A worker cannot go on; the application ends with this message.
    Fatal(String),
    Quit,
}

/// Subtitle events kept while the overlay thread is busy. Only a few sentences fit on the screen, so older ones can go.
const CAPACITY: usize = 64;

/// Queue to the overlay thread. Posting never waits for that thread, and wakes it only when the queue was empty.
#[derive(Default)]
pub struct Mailbox {
    queue: Mutex<VecDeque<AppEvent>>,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Mailbox {
    /// Sets how to wake the overlay thread, which must then [`drain`](Self::drain) once by itself.
    pub fn set_waker(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.wake.set(Box::new(wake));
    }

    pub fn post(&self, event: AppEvent) {
        let mut queue = self.lock();
        let was_empty = queue.is_empty();
        // An unseen partial is replaced by the next version of the same sentence.
        if let Some(AppEvent::Subtitle(SubtitleEvent::Source {
            key: old,
            is_final: false,
            ..
        })) = queue.back()
            && let AppEvent::Subtitle(SubtitleEvent::Source { key: new, .. }) = &event
            && old.id == new.id
        {
            queue.pop_back();
        }
        queue.push_back(event);
        if queue.len() > CAPACITY
            && let Some(i) = queue
                .iter()
                .position(|e| matches!(e, AppEvent::Subtitle(_)))
        {
            queue.remove(i);
        }
        drop(queue);
        if was_empty && let Some(wake) = self.wake.get() {
            wake();
        }
    }

    pub fn drain(&self) -> VecDeque<AppEvent> {
        std::mem::take(&mut *self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<AppEvent>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn source(id: u64, rev: u64, is_final: bool) -> AppEvent {
        AppEvent::Subtitle(SubtitleEvent::Source {
            key: SegmentKey { id, rev },
            text: format!("text {rev}"),
            is_final,
        })
    }

    #[test]
    fn wakes_once_per_batch() {
        let mailbox = Mailbox::default();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        mailbox.set_waker(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        });
        mailbox.post(source(0, 1, true));
        mailbox.post(source(1, 2, true));
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert_eq!(mailbox.drain().len(), 2);
        mailbox.post(AppEvent::Quit);
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn unseen_partials_are_replaced_and_finals_are_not() {
        let mailbox = Mailbox::default();
        for event in [
            source(0, 1, false),
            source(0, 2, false),
            source(0, 3, true),
            source(1, 4, false),
        ] {
            mailbox.post(event);
        }
        assert_eq!(
            Vec::from(mailbox.drain()),
            [source(0, 3, true), source(1, 4, false)]
        );
    }

    #[test]
    fn stays_bounded_without_losing_control_events() {
        let mailbox = Mailbox::default();
        mailbox.post(AppEvent::Quit);
        for i in 0..1000 {
            mailbox.post(source(i, i, true));
        }
        let events = mailbox.drain();
        assert_eq!(events.len(), CAPACITY);
        assert_eq!(events.front(), Some(&AppEvent::Quit));
        assert_eq!(events.back(), Some(&source(999, 999, true)));
    }

    #[test]
    fn debug_output_has_no_text() {
        let shown = format!("{:?}", source(7, 9, true));
        assert!(!shown.contains("text"), "{shown}");
    }
}
