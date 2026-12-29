//! Local speech recognition with tinyasr on a thread of its own, which also owns the microphone.

mod gate;

use std::path::Path;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, select_biased};
use tinyasr::{Event, Files, Models, Options, Session, Vad, VadState, Word};

use crate::audio::{Capture, MonoResampler};
use crate::config::{AudioConfig, Config};
use crate::models;
use gate::SpeechGate;

/// Text is not printed: see [`crate::events::SubtitleEvent`].
#[derive(Clone, PartialEq, Eq)]
pub enum AsrEvent {
    /// The open sentence as heard so far, replacing the one before. Empty: there is none.
    Partial(String),
    /// The open sentence is complete and will not change.
    Final(String),
}

/// Silence that makes the recognizer end an open sentence (3 s at most) even if the microphone goes away.
const CLOSING_SILENCE: usize = 16_000 * 7 / 2;

/// Stops and joins the recognizer when dropped.
pub struct AsrWorker {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for AsrWorker {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Loads the models, opens the microphone and starts recognizing. Returns once all of that worked.
/// `on_exit` is called if the recognizer dies later.
pub fn spawn(
    config: &Config,
    on_event: impl FnMut(AsrEvent) + Send + 'static,
    on_exit: impl FnOnce(String) + Send + 'static,
) -> Result<AsrWorker> {
    let engine = Engine::load(config)?;
    let audio = config.audio.clone();
    let (stop, stopped) = bounded::<()>(0);
    let (ready_tx, ready) = bounded(1);
    let thread = std::thread::Builder::new()
        .name("airsub-asr".into())
        .spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| {
                engine.run(&audio, on_event, &stopped, &ready_tx);
            });
            if std::panic::catch_unwind(run).is_err() {
                on_exit("speech recognition stopped unexpectedly".into());
            }
        })
        .context("cannot start the recognizer thread")?;
    let worker = AsrWorker {
        stop: Some(stop),
        thread: Some(thread),
    };
    ready
        .recv()
        .map_err(|_| anyhow!("the recognizer did not start"))??;
    Ok(worker)
}

/// The loaded models and how to run them.
pub struct Engine {
    models: Models,
    gate_vad: Option<Vad>,
    languages: Vec<String>,
    beam: usize,
    low_cpu: bool,
}

impl Engine {
    pub fn load(config: &Config) -> Result<Self> {
        // Any recognizer model is downloaded together with the detector, so one command is enough for both.
        let wanted = models::published_name(&config.asr.model).unwrap_or("ko");
        let asr = read_model(
            &config.asr.model,
            "asr.model",
            "tinyasr model (.tzf)",
            wanted,
        )?;
        let vad = read_model(
            &config.asr.vad_model,
            "asr.vad_model",
            "Silero VAD model (silero_vad.onnx)",
            wanted,
        )?;
        let mut models = Models::load(Files {
            asr: &asr,
            vad: &vad,
        })
        .map_err(|e| {
            anyhow!(
                "cannot load the models {} and {}: {e}",
                config.asr.model.display(),
                config.asr.vad_model.display()
            )
        })?;
        models.set_threads(config.asr.threads);
        let languages = check_languages(&config.asr.languages, &models.langs())?;
        let gate_vad = if config.asr.skip_silence {
            Some(Vad::from_onnx(&vad).map_err(|e| anyhow!("cannot load the VAD model: {e}"))?)
        } else {
            None
        };
        log::info!(
            "recognizing {} ({} ms chunks)",
            languages.join(", "),
            models.chunk_ms()
        );
        Ok(Self {
            models,
            gate_vad,
            languages,
            beam: config.asr.beam,
            low_cpu: config.asr.low_cpu,
        })
    }

    /// Takes 16 kHz audio and reports what it hears. The recognizer lives as long as the returned value.
    pub fn listen<F: FnMut(AsrEvent)>(&self, on_event: F) -> Listener<'_, F> {
        let languages: Vec<&str> = self.languages.iter().map(String::as_str).collect();
        let options = Options {
            beam: self.beam,
            low_cpu: self.low_cpu,
            ..Options::default()
        };
        let gate = self.gate_vad.as_ref().map(|vad| {
            let mut state = VadState::new();
            let probability = move |chunk: &[f32]| vad.chunk(&mut state, chunk);
            SpeechGate::new(Box::new(probability) as Probability<'_>)
        });
        Listener {
            session: Session::new(&self.models, &languages, options),
            gate,
            passed: Vec::new(),
            text: EventText::default(),
            on_event,
        }
    }

    fn run(
        &self,
        audio: &AudioConfig,
        on_event: impl FnMut(AsrEvent),
        stop: &Receiver<()>,
        ready: &Sender<Result<()>>,
    ) {
        let opened = Capture::open(audio).and_then(|c| Ok((MonoResampler::new(c.rate)?, c)));
        let (mut resampler, mut capture) = match opened {
            Ok(opened) => {
                let _ = ready.send(Ok(()));
                opened
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        log::info!("listening to {:?} at {} Hz", capture.name, capture.rate);
        let mut listener = self.listen(on_event);
        let mut pcm = Vec::new();
        loop {
            let failure = select_biased! {
                recv(stop) -> _ => return,
                recv(capture.failures) -> e => e.unwrap_or_else(|_| "the stream ended".into()),
                recv(capture.blocks) -> block => match block {
                    Err(_) => "the stream ended".into(),
                    Ok(block) => {
                        // Everything that piled up during the last decoding goes in at once.
                        pcm.clear();
                        let mut result = Ok(());
                        for block in std::iter::once(block).chain(capture.blocks.try_iter()) {
                            result = result.and_then(|()| resampler.process(&block, &mut pcm));
                            capture.recycle(block);
                        }
                        let lost = capture.take_lost();
                        if lost > 0 {
                            log::warn!(
                                "recognition is too slow: {:.1} s of audio lost (try asr.low_cpu or asr.beam = 1)",
                                lost as f32 / capture.rate as f32
                            );
                        }
                        listener.push(&pcm);
                        match result {
                            Ok(()) => continue,
                            Err(e) => format!("{e:#}"),
                        }
                    }
                },
            };
            log::warn!("microphone {:?} failed: {failure}", capture.name);
            listener.close_sentence();
            drop(capture);
            match reopen(audio, stop) {
                Some(opened) => (resampler, capture) = opened,
                None => return,
            }
            log::info!("listening to {:?} at {} Hz", capture.name, capture.rate);
        }
    }
}

/// Tries to get a microphone back, less and less often. None: told to stop.
fn reopen(audio: &AudioConfig, stop: &Receiver<()>) -> Option<(MonoResampler, Capture)> {
    let mut wait = Duration::from_millis(500);
    while stop.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
        match Capture::open(audio).and_then(|c| Ok((MonoResampler::new(c.rate)?, c))) {
            Ok(opened) => return Some(opened),
            Err(e) => log::debug!("microphone still unavailable: {e:#}"),
        }
        wait = (wait * 2).min(Duration::from_secs(15));
    }
    None
}

/// How likely a chunk of audio has speech in it.
type Probability<'m> = Box<dyn FnMut(&[f32]) -> f32 + 'm>;

/// A running recognition session.
pub struct Listener<'m, F> {
    session: Session<'m>,
    gate: Option<SpeechGate<Probability<'m>>>,
    passed: Vec<f32>,
    text: EventText,
    on_event: F,
}

impl<F: FnMut(AsrEvent)> Listener<'_, F> {
    pub fn push(&mut self, pcm: &[f32]) {
        let Some(gate) = &mut self.gate else {
            self.feed(pcm);
            return;
        };
        self.passed.clear();
        gate.push(pcm, &mut self.passed);
        let closed = !gate.is_open();
        if !self.passed.is_empty() {
            let passed = std::mem::take(&mut self.passed);
            self.feed(&passed);
            self.passed = passed;
        }
        if closed {
            self.close_sentence(); // no more audio is coming that would end it
        }
    }

    /// Makes the recognizer finish the sentence it is in the middle of, if any.
    pub fn close_sentence(&mut self) {
        if self.text.is_open {
            self.feed(&vec![0.0; CLOSING_SILENCE]);
            // Text made of noise the recognizer's own detector did not take for speech stays open. Once is enough: this
            // is called again with every block of silence.
            self.text.is_open = false;
        }
    }

    fn feed(&mut self, pcm: &[f32]) {
        let events = self.session.push(pcm);
        self.text.convert(events, &mut self.on_event);
    }
}

/// Turns tinyasr's events into whole sentences.
#[derive(Default)]
struct EventText {
    /// The last event was a partial with text.
    is_open: bool,
}

impl EventText {
    fn convert(&mut self, events: Vec<Event>, mut emit: impl FnMut(AsrEvent)) {
        for event in events {
            match event {
                Event::Commit(words) => {
                    let text = join_words(&words);
                    if !text.is_empty() {
                        self.is_open = false;
                        emit(AsrEvent::Final(text));
                    }
                }
                Event::Partial { open, tail } => {
                    let text = join_words(open.iter().chain(&tail));
                    // Nothing to clear if nothing is open.
                    if self.is_open || !text.is_empty() {
                        self.is_open = !text.is_empty();
                        emit(AsrEvent::Partial(text));
                    }
                }
                Event::Language(code) => log::debug!("recognizer switched to {code}"),
                // Replace only comes with a paragraph model, which is not loaded; Eou is a diagnostic.
                Event::Replace(_) | Event::Eou { .. } => {}
            }
        }
    }
}

/// Words with spaces between them, except where the language writes none ([`Word::join`]).
fn join_words<'a>(words: impl IntoIterator<Item = &'a Word>) -> String {
    let mut text = String::new();
    for word in words {
        let part = word.text.trim();
        if part.is_empty() {
            continue;
        }
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(part);
    }
    text
}

/// tinyasr silently ignores languages its model does not have, and then uses all of them.
fn check_languages(wanted: &[String], available: &[&str]) -> Result<Vec<String>> {
    if available.is_empty() {
        bail!("the recognizer model names no languages; it may be damaged");
    }
    if wanted.is_empty() {
        return Ok(available.iter().map(|s| s.to_string()).collect());
    }
    wanted
        .iter()
        .map(|w| {
            let found = available.iter().find(|a| a.eq_ignore_ascii_case(w.trim()));
            found.map(|a| a.to_string()).ok_or_else(|| {
                anyhow!(
                    "asr.languages: the model does not know {w:?}; it has: {}",
                    available.join(", ")
                )
            })
        })
        .collect()
}

fn read_model(path: &Path, key: &str, what: &str, download: &str) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).with_context(|| {
        format!(
            "cannot read the {what} at {}; `airsub models download {download}` installs {download}.tzf and \
             silero_vad.onnx, `airsub models list` shows what is installed, and {key} in the config selects a file \
             (see README). `airsub --demo` runs without models",
            path.display()
        )
    })?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        bail!(
            "{} is gzip-compressed; unpack it first, for example with `gunzip`",
            path.display()
        );
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.0,
            join,
        }
    }

    fn words(texts: &[&str]) -> Vec<Word> {
        texts.iter().map(|t| word(t, false)).collect()
    }

    fn converted(events: Vec<Event>) -> Vec<(bool, String)> {
        let mut out = Vec::new();
        EventText::default().convert(events, |e| {
            out.push(match e {
                AsrEvent::Partial(t) => (false, t),
                AsrEvent::Final(t) => (true, t),
            });
        });
        out
    }

    #[test]
    fn joins_words_as_the_language_writes_them() {
        assert_eq!(
            join_words(&words(&["안녕하세요", "여러분."])),
            "안녕하세요 여러분."
        );
        let chinese = [
            word("你", false),
            word("好", true),
            word("OBS", false),
            word("。", true),
        ];
        assert_eq!(join_words(&chinese), "你好 OBS。");
        assert_eq!(join_words(&words(&["", " a ", ""])), "a");
    }

    #[test]
    fn open_and_tail_make_one_partial_and_commit_a_final() {
        let events = vec![
            Event::Partial {
                open: words(&["Hello"]),
                tail: words(&["wor"]),
            },
            Event::Eou { at: 1.0, p: 0.9 },
            Event::Commit(words(&["Hello", "world."])),
            Event::Partial {
                open: vec![],
                tail: vec![],
            },
        ];
        assert_eq!(
            converted(events),
            [(false, "Hello wor".into()), (true, "Hello world.".into())]
        );
    }

    #[test]
    fn a_partial_can_shrink_and_clear() {
        let partial = |t: &[&str]| Event::Partial {
            open: vec![],
            tail: words(t),
        };
        let events = vec![
            partial(&["a", "b"]),
            partial(&["a"]),
            partial(&[]),
            partial(&[]),
        ];
        assert_eq!(
            converted(events),
            [
                (false, "a b".into()),
                (false, "a".into()),
                (false, String::new())
            ]
        );
    }

    #[test]
    fn languages_are_checked_against_the_model() {
        let ask = |w: &[&str]| {
            let wanted: Vec<_> = w.iter().map(|s| s.to_string()).collect();
            check_languages(&wanted, &["en", "ru", "uz_cyrillic"])
        };
        assert_eq!(ask(&["EN", "uz_Cyrillic"]).unwrap(), ["en", "uz_cyrillic"]);
        assert_eq!(ask(&[]).unwrap().len(), 3);
        let error = ask(&["ko"]).unwrap_err().to_string();
        assert!(error.contains("\"ko\"") && error.contains("en, ru, uz_cyrillic"));
        assert!(check_languages(&[], &[]).is_err());
    }

    #[test]
    fn missing_and_compressed_models_say_what_to_do() {
        let missing = read_model(Path::new("/nonexistent/m.tzf"), "asr.model", "model", "ja");
        let error = missing.unwrap_err().to_string();
        assert!(error.contains("asr.model") && error.contains("/nonexistent/m.tzf"));
        assert!(error.contains("`airsub models download ja`"), "{error}");

        let path = std::env::temp_dir().join(format!("airsub-test-{}.tzf", std::process::id()));
        std::fs::write(&path, [0x1f, 0x8b, 8, 0]).unwrap();
        let compressed = read_model(&path, "asr.model", "model", "ko");
        std::fs::remove_file(&path).unwrap();
        assert!(compressed.unwrap_err().to_string().contains("gunzip"));
    }

    /// Runs real models: `AIRSUB_TEST_CONFIG=config.toml [AIRSUB_TEST_WAV=16k-mono-s16.wav] cargo test -- --ignored`
    #[test]
    #[ignore = "needs downloaded models"]
    fn real_models() {
        let path = std::env::var_os("AIRSUB_TEST_CONFIG").expect("set AIRSUB_TEST_CONFIG");
        let layout = crate::paths::Layout::discover().unwrap();
        let config = Config::load(Some(Path::new(&path)), &layout).unwrap();
        let engine = Engine::load(&config).unwrap();
        let mut finals = Vec::new();
        let mut listener = engine.listen(|e| {
            if let AsrEvent::Final(text) = e {
                finals.push(text);
            }
        });
        listener.push(&vec![0.0; 16_000 * 10]);
        let wav = std::env::var_os("AIRSUB_TEST_WAV").map(|p| std::fs::read(p).unwrap());
        if let Some(wav) = &wav {
            let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            let pcm: Vec<f32> = wav[data..]
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
                .collect();
            for block in pcm.chunks(320) {
                listener.push(block);
            }
            listener.push(&vec![0.0; 16_000 * 6]);
        }
        drop(listener);
        println!("{finals:#?}");
        assert_eq!(finals.is_empty(), wav.is_none());
    }
}
