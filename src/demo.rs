//! Scripted subtitles for trying out the overlay: no microphone, no models, no network.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};

use crate::asr::AsrEvent;
use crate::events::{AppEvent, Mailbox, SubtitleEvent};
use crate::pipeline::Pipeline;

struct Scene {
    /// What the recognizer would show while listening, with a correction now and then.
    partials: &'static [&'static str],
    text: &'static str,
    translation: &'static str,
}

const SCENES: &[Scene] = &[
    Scene {
        partials: &[
            "안녕",
            "안녕하세요",
            "안녕하세요 여러",
            "안녕하세요 여러분 오늘도",
        ],
        text: "안녕하세요 여러분, 오늘도 와 주셔서 감사합니다.",
        translation: "Hello everyone, thank you for coming today.",
    },
    Scene {
        partials: &[
            "This",
            "This over lay",
            "This overlay never",
            "This overlay never takes the focus",
        ],
        text: "This overlay never takes the focus, and clicks go right through it.",
        translation: "이 오버레이는 포커스를 가져가지 않고, 클릭은 그대로 아래 창에 전달됩니다.",
    },
    Scene {
        partials: &["次の", "次のゲームを", "次のゲームを始め"],
        text: "次のゲームを始めましょう。",
        translation: "다음 게임을 시작합시다.",
    },
];

const WORD: Duration = Duration::from_millis(350);
const TRANSLATION: Duration = Duration::from_millis(400);
const SENTENCE: Duration = Duration::from_millis(1200);

/// Stops when dropped.
pub struct Demo {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Demo {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Plays the script over and over, with `pause` in between, long enough to see the subtitles fade out.
pub fn spawn(mailbox: Arc<Mailbox>, pause: Duration) -> Result<Demo> {
    let (stop, stopped) = bounded(0);
    let thread = std::thread::Builder::new()
        .name("airsub-demo".into())
        .spawn(move || while play(&mailbox, &stopped, pause).is_some() {})
        .context("cannot start the demo thread")?;
    Ok(Demo {
        stop: Some(stop),
        thread: Some(thread),
    })
}

/// One time through the script. None: told to stop.
fn play(mailbox: &Arc<Mailbox>, stop: &Receiver<()>, pause: Duration) -> Option<()> {
    let wait = |time| (stop.recv_timeout(time) == Err(RecvTimeoutError::Timeout)).then_some(());
    let mut pipeline = Pipeline::new(mailbox.clone(), None);
    for scene in SCENES {
        for partial in scene.partials {
            pipeline.on_asr(AsrEvent::Partial(partial.to_string()));
            wait(WORD)?;
        }
        let key = pipeline.on_asr(AsrEvent::Final(scene.text.into()));
        wait(TRANSLATION)?;
        mailbox.post(AppEvent::Subtitle(SubtitleEvent::Translation {
            key,
            text: scene.translation.into(),
        }));
        wait(SENTENCE)?;
    }
    wait(pause)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitle::SubtitleState;
    use std::time::Instant;

    #[test]
    fn plays_translated_pairs_and_stops_quickly() {
        let mailbox = Arc::new(Mailbox::default());
        let mut state = SubtitleState::new(2, Duration::from_secs(60), Duration::ZERO);
        let started = Instant::now();
        let demo = spawn(mailbox.clone(), Duration::from_secs(60)).unwrap();
        while !state.lines().iter().any(|l| l.translation.is_some()) {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
            for event in mailbox.drain() {
                if let AppEvent::Subtitle(event) = event {
                    state.apply(event, Instant::now());
                }
            }
        }
        assert_eq!(state.lines()[0].source, SCENES[0].text);
        let stopping = Instant::now();
        drop(demo);
        assert!(stopping.elapsed() < Duration::from_millis(300));
    }
}
