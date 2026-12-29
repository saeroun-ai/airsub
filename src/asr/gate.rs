//! Keeps silence away from the recognizer: only the small voice detector runs while nobody speaks.

use std::collections::VecDeque;

/// Samples per decision of the Silero detector.
pub const CHUNK: usize = 512;
/// Lower than the recognizer's own threshold: it makes the real decision, this one only must not miss a word.
const SPEECH: f32 = 0.3;
/// Audio from before the detection, so the first syllable is whole.
const PREROLL: usize = 16_000 * 7 / 10;
/// The recognizer ends a sentence after at most 3 s of silence; it has to hear that much.
const HANGOVER: usize = 16_000 * 5;

pub struct SpeechGate<P> {
    probability: P,
    chunk: Vec<f32>,
    preroll: VecDeque<f32>,
    quiet: usize,
    open: bool,
}

impl<P: FnMut(&[f32]) -> f32> SpeechGate<P> {
    /// `probability`: that a chunk of [`CHUNK`] samples has speech in it.
    pub fn new(probability: P) -> Self {
        Self {
            probability,
            chunk: Vec::with_capacity(CHUNK),
            preroll: VecDeque::with_capacity(PREROLL + CHUNK),
            quiet: 0,
            open: false,
        }
    }

    /// Appends the part of `audio` worth recognizing to `out`.
    pub fn push(&mut self, mut audio: &[f32], out: &mut Vec<f32>) {
        while !audio.is_empty() {
            let (piece, rest) = audio.split_at(audio.len().min(CHUNK - self.chunk.len()));
            audio = rest;
            self.chunk.extend_from_slice(piece);
            if self.open {
                out.extend_from_slice(piece); // no added delay while somebody speaks
            } else {
                self.preroll.extend(piece);
            }
            if self.chunk.len() < CHUNK {
                break;
            }
            let speech = (self.probability)(&self.chunk) > SPEECH;
            self.chunk.clear();
            self.quiet = if speech { 0 } else { self.quiet + CHUNK };
            if speech && !self.open {
                self.open = true;
                out.extend(self.preroll.drain(..));
            } else if self.quiet >= HANGOVER {
                self.open = false;
            }
            let excess = self.preroll.len().saturating_sub(PREROLL);
            self.preroll.drain(..excess);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loud means speech.
    fn gate() -> SpeechGate<impl FnMut(&[f32]) -> f32> {
        SpeechGate::new(|x: &[f32]| x.iter().fold(0.0f32, |a, b| a.max(b.abs())))
    }

    #[test]
    fn silence_is_held_back() {
        let (mut g, mut out) = (gate(), Vec::new());
        g.push(&vec![0.0; 16_000 * 60], &mut out);
        assert!(out.is_empty() && !g.is_open());
        assert!(g.preroll.len() <= PREROLL);
    }

    #[test]
    fn speech_comes_with_what_was_before_it_and_in_order() {
        let (mut g, mut out) = (gate(), Vec::new());
        g.push(&vec![0.0; 16_000], &mut out);
        let speech: Vec<f32> = (0..1000).map(|i| 0.5 + i as f32 * 1e-4).collect();
        for piece in speech.chunks(77) {
            g.push(piece, &mut out);
        }
        assert!(g.is_open());
        let first = out.iter().position(|&v| v != 0.0).unwrap();
        assert!(first > PREROLL / 2, "{first}");
        assert_eq!(out[first..], speech);
    }

    #[test]
    fn closes_only_after_the_sentence_can_end() {
        let (mut g, mut out) = (gate(), Vec::new());
        g.push(&vec![0.9; CHUNK], &mut out);
        out.clear();
        g.push(&vec![0.0; 16_000 * 30], &mut out);
        assert!(!g.is_open());
        assert!(out.len() >= HANGOVER && out.len() < HANGOVER + CHUNK);
        out.clear();
        g.push(&vec![0.9; CHUNK], &mut out);
        assert!(g.is_open() && out.len() >= PREROLL);
    }
}
