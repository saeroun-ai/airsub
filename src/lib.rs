//! Live subtitles for streaming: microphone -> local recognition -> optional translation -> overlay.

pub mod asr;
pub mod audio;
pub mod camera;
pub mod config;
pub mod demo;
pub mod editor;
pub mod events;
pub mod models;
pub mod overlay;
pub mod paths;
pub mod pipeline;
pub mod position;
pub mod render;
pub mod subtitle;
pub mod translate;
