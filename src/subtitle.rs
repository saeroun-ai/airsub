//! Which sentences are on the screen, and for how long. No clocks and no drawing in here.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::events::{SegmentKey, SubtitleEvent};

/// A sentence and, once it is there, the translation of exactly this text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub key: SegmentKey,
    pub source: String,
    pub translation: Option<String>,
    pub is_final: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Visibility {
    Hidden,
    /// Shown at `opacity` (0 to 1); look again at `next`.
    Shown {
        opacity: f32,
        next: Instant,
    },
}

/// Time between two steps of the fade-out.
const FADE_STEP: Duration = Duration::from_millis(33);

#[derive(Debug)]
pub struct SubtitleState {
    lines: VecDeque<Line>,
    max_lines: usize,
    hold: Duration,
    fade: Duration,
    last_activity: Option<Instant>,
}

impl SubtitleState {
    pub fn new(max_lines: usize, hold: Duration, fade: Duration) -> Self {
        Self {
            lines: VecDeque::new(),
            max_lines: max_lines.max(1),
            hold,
            fade,
            last_activity: None,
        }
    }

    pub fn fade(&self) -> Duration {
        self.fade
    }

    /// Oldest first.
    pub fn lines(&self) -> &VecDeque<Line> {
        &self.lines
    }

    /// Returns whether what is on the screen changed.
    pub fn apply(&mut self, event: SubtitleEvent, now: Instant) -> bool {
        let changed = match event {
            SubtitleEvent::Source {
                key,
                text,
                is_final,
            } => self.set_source(key, text, is_final),
            SubtitleEvent::Translation { key, text } => self.set_translation(key, text),
        };
        if changed {
            self.last_activity = Some(now);
        }
        changed
    }

    fn set_source(&mut self, key: SegmentKey, text: String, is_final: bool) -> bool {
        let place = self.lines.iter().position(|l| l.key.id == key.id);
        if text.is_empty() {
            return place.is_some_and(|i| self.lines.remove(i).is_some());
        }
        if let Some(i) = place {
            let line = &mut self.lines[i];
            if line.key.rev >= key.rev {
                return false;
            }
            line.key = key;
            line.is_final = is_final;
            if line.source == text {
                return false; // the translation still fits, too
            }
            line.source = text;
            line.translation = None;
            return true;
        }
        if self.lines.back().is_some_and(|l| l.key.id > key.id) {
            return false; // older than everything newer that is already shown
        }
        self.lines.push_back(Line {
            key,
            source: text,
            translation: None,
            is_final,
        });
        while self.lines.len() > self.max_lines {
            self.lines.pop_front();
        }
        true
    }

    fn set_translation(&mut self, key: SegmentKey, text: String) -> bool {
        match self.lines.iter_mut().find(|l| l.key == key) {
            Some(line) if !text.is_empty() && line.translation.as_ref() != Some(&text) => {
                line.translation = Some(text);
                true
            }
            _ => false, // an edited or scrolled-out sentence
        }
    }

    /// When the sentences start to fade out, unless there is news until then.
    pub fn fade_at(&self) -> Option<Instant> {
        self.last_activity.map(|last| last + self.hold)
    }

    /// Forgets all sentences once they have faded out.
    pub fn visibility(&mut self, now: Instant) -> Visibility {
        let Some(last) = self.last_activity.filter(|_| !self.lines.is_empty()) else {
            self.clear();
            return Visibility::Hidden;
        };
        let fade_at = last + self.hold;
        if now < fade_at {
            return Visibility::Shown {
                opacity: 1.0,
                next: fade_at,
            };
        }
        let faded = now - fade_at;
        if faded >= self.fade {
            self.clear();
            return Visibility::Hidden;
        }
        // Steps start at fixed times, not at `now`: whoever asks in between, for whatever reason, gets the same opacity
        // and the same deadline, and has nothing to draw.
        let begun = FADE_STEP * (faded.as_nanos() / FADE_STEP.as_nanos()) as u32;
        Visibility::Shown {
            opacity: 1.0 - begun.as_secs_f32() / self.fade.as_secs_f32(),
            next: fade_at + (begun + FADE_STEP).min(self.fade),
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.last_activity = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: Duration = Duration::from_millis(1000);
    const FADE: Duration = Duration::from_millis(100);

    fn state() -> SubtitleState {
        SubtitleState::new(2, HOLD, FADE)
    }

    fn key(id: u64, rev: u64) -> SegmentKey {
        SegmentKey { id, rev }
    }

    fn source(id: u64, rev: u64, text: &str, is_final: bool) -> SubtitleEvent {
        SubtitleEvent::Source {
            key: key(id, rev),
            text: text.into(),
            is_final,
        }
    }

    fn translation(id: u64, rev: u64, text: &str) -> SubtitleEvent {
        SubtitleEvent::Translation {
            key: key(id, rev),
            text: text.into(),
        }
    }

    fn shown(s: &SubtitleState) -> Vec<(&str, Option<&str>)> {
        s.lines()
            .iter()
            .map(|l| (l.source.as_str(), l.translation.as_deref()))
            .collect()
    }

    #[test]
    fn partial_grows_into_final_and_old_lines_scroll_out() {
        let (mut s, t) = (state(), Instant::now());
        assert!(s.apply(source(0, 1, "안녕", false), t));
        assert!(s.apply(source(0, 2, "안녕하세요.", true), t));
        assert!(s.apply(source(1, 3, "반갑", false), t));
        assert_eq!(shown(&s), [("안녕하세요.", None), ("반갑", None)]);
        assert!(s.apply(source(2, 4, "셋", true), t));
        assert_eq!(shown(&s), [("반갑", None), ("셋", None)]);
    }

    #[test]
    fn cleared_partial_disappears() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "음", false), t);
        assert!(s.apply(source(0, 2, "", false), t));
        assert!(!s.apply(source(0, 3, "", false), t));
        assert_eq!(s.visibility(t), Visibility::Hidden);
    }

    #[test]
    fn translations_pair_by_sentence_in_any_order() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "하나", true), t);
        s.apply(source(1, 2, "둘", true), t);
        assert!(s.apply(translation(1, 2, "two"), t));
        assert!(s.apply(translation(0, 1, "one"), t));
        assert_eq!(shown(&s), [("하나", Some("one")), ("둘", Some("two"))]);
    }

    #[test]
    fn stale_translation_is_dropped() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "나는", false), t);
        assert!(s.apply(translation(0, 1, "I"), t));
        s.apply(source(0, 2, "나는 간다.", true), t);
        assert_eq!(shown(&s), [("나는 간다.", None)]);
        assert!(!s.apply(translation(0, 1, "I"), t));
        assert!(!s.apply(translation(9, 9, "?"), t));
        assert_eq!(shown(&s), [("나는 간다.", None)]);
    }

    #[test]
    fn same_text_keeps_its_translation() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "네.", false), t);
        s.apply(translation(0, 1, "Yes."), t);
        assert!(!s.apply(source(0, 2, "네.", true), t));
        assert_eq!(shown(&s), [("네.", Some("Yes."))]);
        assert!(s.lines()[0].is_final);
    }

    #[test]
    fn late_source_versions_are_ignored() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(3, 7, "new", true), t);
        assert!(!s.apply(source(3, 6, "old", false), t));
        assert!(!s.apply(source(2, 5, "older", true), t));
        assert_eq!(shown(&s), [("new", None)]);
    }

    #[test]
    fn holds_fades_and_hides() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "끝.", true), t);
        assert_eq!(
            s.visibility(t),
            Visibility::Shown {
                opacity: 1.0,
                next: t + HOLD
            }
        );
        let Visibility::Shown { opacity, next } = s.visibility(t + HOLD + FADE / 2) else {
            panic!("hidden too early");
        };
        assert!((opacity - 0.67).abs() < 0.01);
        assert_eq!(next, t + HOLD + FADE_STEP * 2);
        assert_eq!(s.visibility(t + HOLD + FADE), Visibility::Hidden);
        assert!(s.lines().is_empty());
        // A translation that comes after that does not bring the sentence back.
        assert!(!s.apply(translation(0, 1, "End."), t + HOLD + FADE));
    }

    #[test]
    fn fade_steps_do_not_depend_on_when_they_are_looked_at() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "끝.", true), t);
        let fade_at = t + HOLD;
        for (from, to) in [(0, 33), (33, 66), (66, 99), (99, 100)] {
            let first = s.visibility(fade_at + Duration::from_millis(from));
            let Visibility::Shown { opacity, next } = first else {
                panic!("hidden too early");
            };
            assert!((opacity - (1.0 - from as f32 / 100.0)).abs() < 0.001);
            assert_eq!(next, fade_at + Duration::from_millis(to));
            for micros in (from * 1000..to * 1000).step_by(50) {
                let now = fade_at + Duration::from_micros(micros);
                assert_eq!(s.visibility(now), first);
            }
        }
        assert_eq!(s.visibility(fade_at + FADE), Visibility::Hidden);
    }

    #[test]
    fn activity_restarts_the_timer_and_repeats_do_not() {
        let (mut s, t) = (state(), Instant::now());
        s.apply(source(0, 1, "하나", true), t);
        let later = t + HOLD + FADE / 2;
        s.apply(translation(0, 1, "one"), later);
        assert!(matches!(s.visibility(later), Visibility::Shown { opacity, .. } if opacity == 1.0));
        s.apply(translation(0, 1, "one"), later + HOLD);
        assert_eq!(s.visibility(later + HOLD + FADE), Visibility::Hidden);
    }

    #[test]
    fn no_fade_time_hides_at_once() {
        let (mut s, t) = (SubtitleState::new(1, HOLD, Duration::ZERO), Instant::now());
        s.apply(source(0, 1, "x", true), t);
        assert_eq!(s.visibility(t + HOLD), Visibility::Hidden);
    }
}
