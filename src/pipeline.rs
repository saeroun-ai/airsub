//! Numbers the recognizer's sentences and hands each version to the overlay and to the translator.

use std::sync::Arc;

use crate::asr::AsrEvent;
use crate::events::{AppEvent, Mailbox, SegmentKey, SubtitleEvent};
use crate::translate::{Job, TranslateSender};

pub struct Pipeline {
    ui: Arc<Mailbox>,
    translator: Option<TranslateSender>,
    key: SegmentKey,
}

impl Pipeline {
    pub fn new(ui: Arc<Mailbox>, translator: Option<TranslateSender>) -> Self {
        Self {
            ui,
            translator,
            key: SegmentKey { id: 0, rev: 0 },
        }
    }

    /// Never waits: neither for the overlay nor for the translator. Returns the version the text got.
    pub fn on_asr(&mut self, event: AsrEvent) -> SegmentKey {
        let (text, is_final) = match event {
            AsrEvent::Partial(text) => (text, false),
            AsrEvent::Final(text) => (text, true),
        };
        self.key.rev += 1;
        let key = self.key;
        self.ui.post(AppEvent::Subtitle(SubtitleEvent::Source {
            key,
            text: text.clone(),
            is_final,
        }));
        if let Some(translator) = &self.translator {
            translator.submit(Job {
                key,
                text,
                is_final,
            });
        }
        if is_final {
            self.key.id += 1;
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_sentences_are_numbered() {
        let ui = Arc::new(Mailbox::default());
        let mut p = Pipeline::new(ui.clone(), None);
        let keys = [
            p.on_asr(AsrEvent::Partial("a".into())),
            p.on_asr(AsrEvent::Final("a b.".into())),
            p.on_asr(AsrEvent::Partial("c".into())),
        ];
        assert_eq!(keys.map(|k| (k.id, k.rev)), [(0, 1), (0, 2), (1, 3)]);
        assert_eq!(ui.drain().len(), 2); // the unseen partial was replaced
    }
}
