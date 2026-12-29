//! Configuration file: TOML, every key optional, unknown keys rejected.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Deserializer};

use crate::paths::{Kind, Layout, is_present};
use crate::position::{Position, Vertical};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub audio: AudioConfig,
    pub asr: AsrConfig,
    pub translate: TranslateConfig,
    pub output: OutputConfig,
    pub overlay: OverlayConfig,
    pub camera: CameraConfig,
    pub style: StyleConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioConfig {
    /// Empty: the system default input. Otherwise an id or (part of) a name from `--list-devices`.
    pub device: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AsrConfig {
    /// Uncompressed tinyasr model (`.tzf`). [`Config::load`] makes it a full path: see [`Layout::resolve`].
    pub model: PathBuf,
    /// Silero VAD v5/v6. Likewise.
    pub vad_model: PathBuf,
    /// Language codes of the model to recognize in. Empty: all of the model's.
    pub languages: Vec<String>,
    pub threads: usize,
    pub beam: usize,
    pub low_cpu: bool,
    /// Do not run the recognizer while nobody speaks.
    pub skip_silence: bool,
}

impl Default for AsrConfig {
    fn default() -> Self {
        Self {
            model: PathBuf::new(),
            vad_model: PathBuf::new(),
            languages: Vec::new(),
            threads: 2,
            beam: 4,
            low_cpu: false,
            skip_silence: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    None,
    OpenAi,
    Ollama,
    DeepL,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TranslateConfig {
    pub provider: Provider,
    pub target: String,
    /// Empty: let the provider detect it.
    pub source: String,
    /// Empty: the provider's default endpoint.
    pub base_url: String,
    pub model: String,
    /// *Name* of the environment variable with the key. Empty: the provider's default name for its official service, and
    /// no key for any other `base_url`.
    pub api_key_env: String,
    pub temperature: Option<f32>,
    pub timeout_ms: u64,
    pub max_in_flight: usize,
    /// Also translate the sentence that is still being spoken.
    pub partials: bool,
    pub partial_debounce_ms: u64,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            provider: Provider::None,
            target: "en".into(),
            source: String::new(),
            base_url: String::new(),
            model: String::new(),
            api_key_env: String::new(),
            temperature: None,
            timeout_ms: 5000,
            max_in_flight: 2,
            partials: false,
            partial_debounce_ms: 400,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Auto,
    Windows,
    Macos,
    Wayland,
    X11,
}

/// Where the subtitles go. The camera is not touched unless it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConfig {
    pub screen: bool,
    pub camera: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            screen: true,
            camera: false,
        }
    }
}

/// The virtual camera: a real one's picture with the subtitles in it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraConfig {
    /// `default`: the system's first physical camera. `test`: a test picture, and no physical camera is opened. Otherwise
    /// an id or a name from `--list-cameras`.
    pub device: String,
    /// `auto`: the system's virtual camera. Linux also has `v4l2`, `pipewire` and `/dev/videoN`, and Windows `mf` and
    /// `directshow`. One that is named is never replaced by another.
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub show_original: bool,
    pub show_translation: bool,
    /// See [`Position`].
    pub position_x: f32,
    pub position_y: f32,
    /// Fractions of the picture.
    pub max_width: f32,
    pub max_height: f32,
    /// Multiplies the sizes in `[style]`, which are for a picture of 720 lines.
    pub text_scale: f32,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            device: Self::DEFAULT_DEVICE.into(),
            output: "auto".into(),
            width: 1280,
            height: 720,
            fps: 30,
            show_original: true,
            show_translation: true,
            position_x: 0.5,
            position_y: 0.95,
            max_width: 0.9,
            max_height: 0.4,
            text_scale: 1.0,
        }
    }
}

impl CameraConfig {
    pub const DEFAULT_DEVICE: &str = "default";
    pub const TEST_DEVICE: &str = "test";

    pub fn position(&self) -> Position {
        Position {
            x: self.position_x,
            y: Vertical::At(self.position_y),
        }
    }

    /// Physical pixels per logical pixel, so that the subtitles look the same at every resolution.
    pub fn scale(&self) -> f32 {
        self.width.min(self.height) as f32 / 720.0 * self.text_scale
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OverlayConfig {
    pub backend: Backend,
    /// Empty: the primary monitor. Otherwise its index (from 0) or part of its name.
    pub monitor: String,
    pub max_lines: usize,
    /// Fractions of the monitor.
    pub max_width: f32,
    pub max_height: f32,
    /// See [`Position`].
    pub position_x: f32,
    /// None, written as `"margin_top"`: that many logical pixels below the top.
    #[serde(deserialize_with = "vertical")]
    pub position_y: Option<f32>,
    /// Logical pixels.
    pub margin_top: f32,
    pub show_original: bool,
    pub show_translation: bool,
    pub hold_ms: u64,
    pub fade_ms: u64,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            backend: Backend::Auto,
            monitor: String::new(),
            max_lines: 2,
            max_width: 0.8,
            max_height: 0.4,
            position_x: 0.5,
            position_y: None,
            margin_top: 24.0,
            show_original: true,
            show_translation: true,
            hold_ms: 6000,
            fade_ms: 400,
        }
    }
}

/// Sizes are logical pixels: they are multiplied by the monitor's scale.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyleConfig {
    /// Empty: the system sans-serif. Missing glyphs come from other installed fonts.
    pub font_family: String,
    pub font_weight: u16,
    pub font_size: f32,
    pub translation_font_size: f32,
    pub line_height: f32,
    pub text_color: Color,
    pub translation_color: Color,
    pub background_color: Color,
    pub corner_radius: f32,
    pub padding: f32,
    pub stroke_color: Color,
    pub stroke_width: f32,
    pub shadow_color: Color,
    pub shadow_offset: f32,
}

impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            font_weight: 600,
            font_size: 30.0,
            translation_font_size: 26.0,
            line_height: 1.3,
            text_color: Color([255, 255, 255, 255]),
            translation_color: Color([255, 226, 122, 255]),
            background_color: Color([0, 0, 0, 150]),
            corner_radius: 14.0,
            padding: 16.0,
            stroke_color: Color([0, 0, 0, 230]),
            stroke_width: 1.5,
            shadow_color: Color([0, 0, 0, 140]),
            shadow_offset: 2.0,
        }
    }
}

/// `#RRGGBB` or `#RRGGBBAA`, straight alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 4]);

impl Color {
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) || !matches!(hex.len(), 6 | 8) {
            return None;
        }
        let mut rgba = [255; 4];
        for (i, out) in rgba.iter_mut().enumerate().take(hex.len() / 2) {
            *out = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(rgba))
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| {
            serde::de::Error::custom("invalid color, expected \"#RRGGBB\" or \"#RRGGBBAA\"")
        })
    }
}

/// What `overlay.position_y` says instead of a number to keep the distance of `overlay.margin_top`.
pub const MARGIN_TOP: &str = "margin_top";

fn vertical<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f32>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(f32),
        Name(String),
    }
    match Value::deserialize(d) {
        Ok(Value::Number(y)) => Ok(Some(y)),
        Ok(Value::Name(name)) if name == MARGIN_TOP => Ok(None),
        _ => Err(serde::de::Error::custom(
            "invalid position_y, expected a number from 0.0 to 1.0 or \"margin_top\"",
        )),
    }
}

/// What is wrong in `text`, and where, without quoting it: a key that was put into the file by mistake must not end up in
/// a terminal or a log. toml's own message shows the whole line, and serde's repeat the value.
fn explain(error: &toml::de::Error, text: &str) -> String {
    let message = error.message();
    let message = match message.rsplit_once(", expected ") {
        // The name of an unknown setting is needed to find it.
        Some((what, expected)) if !message.starts_with("unknown field") => {
            let what = what.split([':', '`', '"']).next().unwrap_or_default();
            format!("{}, expected {expected}", what.trim_end())
        }
        _ => message.into(),
    };
    match error.span() {
        Some(span) => {
            let before = text.bytes().take(span.start);
            let line = 1 + before.filter(|b| *b == b'\n').count();
            format!("line {line}: {message}")
        }
        None => message,
    }
}

impl Config {
    /// Reads `path`, or the usual place, where a missing file means the default settings.
    pub fn load(path: Option<&Path>, layout: &Layout) -> Result<Self> {
        let required = path.is_some();
        let path = layout.config_in_use(path);
        let mut config = match std::fs::read_to_string(&path) {
            Ok(text) => {
                Self::parse(&text).with_context(|| format!("invalid config {}", path.display()))?
            }
            Err(e) if !required && !is_present(&path) => {
                log::debug!("no config {}: {e}", path.display());
                Self::default()
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot read config {}", path.display()));
            }
        };
        let asr = &mut config.asr;
        asr.model = layout.resolve(Kind::Asr, &asr.model, &path);
        asr.vad_model = layout.resolve(Kind::Vad, &asr.vad_model, &path);
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self> {
        // Not kept as the source of the new error, which would be printed as well.
        let config: Self = toml::from_str(text).map_err(|e| anyhow!(explain(&e, text)))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        let in_range = |name: &str, v: f32, min: f32, max: f32| {
            ensure!(
                v >= min && v <= max,
                "{name} = {v} is out of range ({min} to {max})"
            );
            Ok(())
        };
        let (a, t, o, s) = (&self.asr, &self.translate, &self.overlay, &self.style);
        let c = &self.camera;
        in_range("asr.threads", a.threads as f32, 1.0, 64.0)?;
        in_range("asr.beam", a.beam as f32, 1.0, 16.0)?;
        in_range("overlay.max_lines", o.max_lines as f32, 1.0, 10.0)?;
        in_range("overlay.max_width", o.max_width, 0.1, 1.0)?;
        in_range("overlay.max_height", o.max_height, 0.05, 1.0)?;
        in_range("overlay.margin_top", o.margin_top, 0.0, 4000.0)?;
        in_range("overlay.position_x", o.position_x, 0.0, 1.0)?;
        in_range("overlay.position_y", o.position_y.unwrap_or(0.0), 0.0, 1.0)?;
        in_range("overlay.hold_ms", o.hold_ms as f32, 100.0, 3_600_000.0)?;
        in_range("overlay.fade_ms", o.fade_ms as f32, 0.0, 10_000.0)?;
        in_range("camera.width", c.width as f32, 160.0, 3840.0)?;
        in_range("camera.height", c.height as f32, 120.0, 2160.0)?;
        in_range("camera.fps", c.fps as f32, 1.0, 60.0)?;
        in_range("camera.position_x", c.position_x, 0.0, 1.0)?;
        in_range("camera.position_y", c.position_y, 0.0, 1.0)?;
        in_range("camera.max_width", c.max_width, 0.1, 1.0)?;
        in_range("camera.max_height", c.max_height, 0.05, 1.0)?;
        in_range("camera.text_scale", c.text_scale, 0.25, 4.0)?;
        ensure!(
            c.width.is_multiple_of(2) && c.height.is_multiple_of(2),
            "camera.width and camera.height must be even: video formats store colors for pairs of pixels"
        );
        for (name, value) in [("device", &c.device), ("output", &c.output)] {
            ensure!(
                !value.trim().is_empty(),
                "camera.{name} is empty: leave the line out for the default"
            );
        }
        for (name, original, translation) in [
            ("overlay", o.show_original, o.show_translation),
            ("camera", c.show_original, c.show_translation),
        ] {
            ensure!(
                original || translation,
                "{name}.show_original and {name}.show_translation are both false, so there would be nothing to show"
            );
        }
        in_range("style.font_size", s.font_size, 6.0, 300.0)?;
        in_range(
            "style.translation_font_size",
            s.translation_font_size,
            6.0,
            300.0,
        )?;
        in_range("style.font_weight", s.font_weight.into(), 100.0, 900.0)?;
        in_range("style.line_height", s.line_height, 0.8, 3.0)?;
        in_range("style.corner_radius", s.corner_radius, 0.0, 300.0)?;
        in_range("style.padding", s.padding, 0.0, 300.0)?;
        in_range("style.stroke_width", s.stroke_width, 0.0, 30.0)?;
        in_range("style.shadow_offset", s.shadow_offset, 0.0, 30.0)?;

        if t.provider == Provider::None {
            return Ok(());
        }
        in_range(
            "translate.timeout_ms",
            t.timeout_ms as f32,
            100.0,
            120_000.0,
        )?;
        in_range("translate.max_in_flight", t.max_in_flight as f32, 1.0, 16.0)?;
        in_range(
            "translate.partial_debounce_ms",
            t.partial_debounce_ms as f32,
            50.0,
            10_000.0,
        )?;
        if let Some(temperature) = t.temperature {
            in_range("translate.temperature", temperature, 0.0, 2.0)?;
        }
        if t.target.trim().is_empty() {
            bail!("translate.target is empty: set a language code such as \"en\" or \"ko\"");
        }
        if matches!(t.provider, Provider::OpenAi | Provider::Ollama) && t.model.trim().is_empty() {
            bail!("translate.model is empty: set the name of the model to translate with");
        }
        Ok(())
    }

    /// Locale for picking between the regional shapes of shared Han characters.
    pub fn font_locale(&self) -> &'static str {
        let translate = (self.translate.provider != Provider::None)
            .then_some([&self.translate.target, &self.translate.source]);
        let codes = self
            .asr
            .languages
            .iter()
            .chain(translate.into_iter().flatten());
        for code in codes.map(|c| c.to_ascii_lowercase().replace('_', "-")) {
            match code.split('-').next().unwrap_or_default() {
                "ja" => return "ja",
                "yue" => return "zh-HK",
                "zh" if code.contains("hant") || code.contains("tw") => return "zh-TW",
                "zh" => return "zh-CN",
                _ => {}
            }
        }
        "ko"
    }
}

impl OverlayConfig {
    pub fn position(&self) -> Position {
        Position {
            x: self.position_x,
            y: self
                .position_y
                .map_or(Vertical::Margin(self.margin_top), Vertical::At),
        }
    }

    pub fn hold(&self) -> Duration {
        Duration::from_millis(self.hold_ms)
    }

    pub fn fade(&self) -> Duration {
        Duration::from_millis(self.fade_ms)
    }
}

/// Finds a configured monitor (index or part of a name) among `names`; empty: the first.
pub fn match_monitor(names: &[String], wanted: &str) -> Option<usize> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return (!names.is_empty()).then_some(0);
    }
    if let Ok(i) = wanted.parse::<usize>() {
        return (i < names.len()).then_some(i);
    }
    let wanted = wanted.to_lowercase();
    names
        .iter()
        .position(|n| n.to_lowercase().contains(&wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_the_default_and_stays_local() {
        let c = Config::parse("").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.translate.provider, Provider::None);
        assert_eq!(c.overlay.max_lines, 2);
    }

    #[test]
    fn example_file_is_valid_and_documents_the_defaults() {
        let mut c = Config::parse(include_str!("../config.example.toml")).unwrap();
        // The file names the models that an empty setting stands for.
        for (model, kind) in [
            (&mut c.asr.model, Kind::Asr),
            (&mut c.asr.vad_model, Kind::Vad),
        ] {
            assert_eq!(std::mem::take(model), Path::new(kind.default_name()));
        }
        assert_eq!(c, Config::default());
    }

    #[test]
    fn the_camera_is_off_unless_asked_for() {
        let c = Config::default();
        assert!(c.output.screen && !c.output.camera);
        assert_eq!(c.camera.device, "default");
        let hd = "[output]\ncamera = true\n[camera]\nwidth = 1920\nheight = 1080\nfps = 60";
        let c = Config::parse(hd).unwrap();
        assert!(c.output.screen && c.output.camera);
        assert_eq!(c.camera.scale(), 1.5);
    }

    #[test]
    fn positions_are_numbers_or_the_margin() {
        let y = |text: &str| Config::parse(text).unwrap().overlay.position().y;
        assert_eq!(y(""), Vertical::Margin(24.0));
        assert_eq!(y("[overlay]\nposition_y = 1"), Vertical::At(1.0));
        assert_eq!(y("[overlay]\nposition_y = 0.25"), Vertical::At(0.25));
        assert_eq!(
            y("[overlay]\nposition_y = \"margin_top\"\nmargin_top = 5.0"),
            Vertical::Margin(5.0)
        );
    }

    #[test]
    fn colors() {
        assert_eq!(Color::parse("#102030"), Some(Color([16, 32, 48, 255])));
        assert_eq!(Color::parse("#10203040"), Some(Color([16, 32, 48, 64])));
        for bad in ["", "#", "102030", "#1020", "#GG0000", "#가각", "#+1+1+1"] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn mistakes_name_the_key() {
        let cases = [
            ("[overlay]\nmax_lines = 0", "overlay.max_lines"),
            ("[overlay]\nmax_width = 1.5", "overlay.max_width"),
            ("[overlay]\nposition_x = -0.1", "overlay.position_x"),
            ("[overlay]\nposition_y = 1.1", "overlay.position_y"),
            ("[overlay]\nposition_y = \"top\"", "margin_top"),
            ("[overlay]\nposition_y = nan", "overlay.position_y"),
            (
                "[overlay]\nshow_original = false\nshow_translation = false",
                "overlay.show_original",
            ),
            ("[camera]\nwidth = 5000", "camera.width"),
            ("[camera]\nheight = 721", "camera.height"),
            ("[camera]\nfps = 0", "camera.fps"),
            ("[camera]\nfps = 120", "camera.fps"),
            ("[camera]\ndevice = \" \"", "camera.device"),
            ("[camera]\nposition_y = 2.0", "camera.position_y"),
            (
                "[camera]\nshow_original = false\nshow_translation = false",
                "camera.show_original",
            ),
            ("[style]\nfont_size = nan", "style.font_size"),
            ("[style]\ntext_color = \"red\"", "#RRGGBB"),
            ("[translate]\napi_key = \"secret\"", "api_key_env"),
            ("[translate]\nprovider = \"openai\"", "translate.model"),
            (
                "[translate]\nprovider = \"deepl\"\ntarget = \" \"",
                "translate.target",
            ),
        ];
        for (text, expected) in cases {
            let error = format!("{:#}", Config::parse(text).unwrap_err());
            assert!(error.contains(expected), "{text}: {error}");
        }
    }

    #[test]
    fn mistakes_name_the_line_and_do_not_quote_the_file() {
        let cases = [
            ("api_key = \"hunter2\"", "unknown field `api_key`"),
            ("api_key = hunter2", "quoted"),
            ("model = \"hunter2", "line 3"),
            ("provider = \"hunter2\"", "`openai`"),
            ("timeout_ms = \"hunter2, expected x\"", "invalid type"),
            ("temperature = \"hunter2\"", "invalid type"),
            ("target = [\"hunter2\"]", "invalid type"),
            ("[style]\ntext_color = \"hunter2\"", "#RRGGBBAA"),
        ];
        for (text, expected) in cases {
            let error = Config::parse(&format!("# hunter2\n[translate]\n{text}")).unwrap_err();
            for shown in [format!("{error:#}"), format!("{error:?}")] {
                assert!(!shown.contains("hunter2"), "{shown}");
                assert!(shown.contains(expected), "{text}: {shown}");
                assert!(shown.contains("line "), "{shown}");
            }
        }
        let error = Config::parse("[asr]\n\nbeam = \"x\"").unwrap_err();
        assert!(error.to_string().starts_with("line 3: "), "{error}");
    }

    #[test]
    fn missing_explicit_file_is_an_error() {
        let layout = Layout::new("/nonexistent".into(), None);
        let path = Path::new("/nonexistent/airsub.toml");
        let error = Config::load(Some(path), &layout).unwrap_err();
        assert!(format!("{error:#}").contains("/nonexistent/airsub.toml"));
    }

    #[test]
    fn han_locale_follows_the_languages() {
        let locale = |text: &str| Config::parse(text).unwrap().font_locale();
        assert_eq!(locale(""), "ko");
        assert_eq!(locale("[asr]\nlanguages = [\"ja\"]"), "ja");
        assert_eq!(locale("[asr]\nlanguages = [\"zh_hant\"]"), "zh-TW");
        assert_eq!(
            locale("[translate]\nprovider = \"deepl\"\ntarget = \"zh\""),
            "zh-CN"
        );
        // The target of a disabled translation does not matter.
        assert_eq!(locale("[translate]\ntarget = \"ja\""), "ko");
    }

    #[test]
    fn monitors() {
        let names = ["DP-1".to_string(), "HDMI-A-1 LG".to_string()];
        assert_eq!(match_monitor(&names, ""), Some(0));
        assert_eq!(match_monitor(&names, "1"), Some(1));
        assert_eq!(match_monitor(&names, "hdmi"), Some(1));
        assert_eq!(match_monitor(&names, "2"), None);
        assert_eq!(match_monitor(&names, "eDP"), None);
        assert_eq!(match_monitor(&[], ""), None);
    }
}
