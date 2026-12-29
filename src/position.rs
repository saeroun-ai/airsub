//! Where the subtitles are on the screen and in the camera picture, and how that gets into the settings file and out of it.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, ensure};
use toml_edit::{DocumentMut, Item, TableLike, Value};

use crate::config::{Config, MARGIN_TOP};
use crate::paths::{is_present, new_file, publish};

/// The place of the box with the text in its frame, the monitor or the camera picture, as a share of the room that the box
/// leaves: 0 is at the left or upper edge, 1 at the right or lower one, 0.5 in the middle. So a box of any size is
/// inside, and one at the lower edge grows upwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub x: f32,
    pub y: Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vertical {
    /// A share, see [`Position`].
    At(f32),
    /// This many logical pixels below the upper edge.
    Margin(f32),
}

impl Position {
    /// The upper left corner of a box of the size `image` in `frame`. `scale` is that of the frame.
    pub fn origin(self, frame: (u32, u32), image: (u32, u32), scale: f32) -> (u32, u32) {
        let room = (
            frame.0.saturating_sub(image.0),
            frame.1.saturating_sub(image.1),
        );
        let share = |of: u32, share: f32| (f64::from(of) * f64::from(share.clamp(0.0, 1.0))) as u32;
        let top = match self.y {
            Vertical::At(y) => share(room.1, y),
            Vertical::Margin(margin) => ((margin * scale).round() as u32).min(room.1),
        };
        (share(room.0, self.x), top)
    }
}

/// What has a position of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Target {
    /// Subtitles over the screen
    Screen,
    /// Subtitles in the picture of the virtual camera
    Camera,
}

impl Target {
    pub fn position(self, config: &Config) -> Position {
        match self {
            Self::Screen => config.overlay.position(),
            Self::Camera => config.camera.position(),
        }
    }

    /// Where it is without settings. The margin is a setting of its own and stays.
    pub fn default_position(self, config: &Config) -> Position {
        let mut default = Config::default();
        default.overlay.margin_top = config.overlay.margin_top;
        self.position(&default)
    }

    /// Changes `config` like [`edited`] changes the file.
    fn set_position(self, config: &mut Config, position: Position) {
        let y = match position.y {
            Vertical::At(y) => Some(rounded(y) as f32),
            Vertical::Margin(_) => None,
        };
        let x = rounded(position.x) as f32;
        match self {
            Self::Screen => (config.overlay.position_x, config.overlay.position_y) = (x, y),
            Self::Camera => {
                config.camera.position_x = x;
                config.camera.position_y = y.unwrap_or(0.0);
            }
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Screen => "overlay",
            Self::Camera => "camera",
        }
    }
}

/// Finer than a pixel of any monitor, and still readable.
fn rounded(share: f32) -> f64 {
    (f64::from(share.clamp(0.0, 1.0)) * 10_000.0).round() / 10_000.0
}

/// Writes the position to the settings file, as it is now, and changes nothing else in it. The file is replaced in one
/// step; if anything goes wrong, the old one stays.
pub fn save(path: &Path, target: Target, position: Position) -> Result<()> {
    let failed = || format!("cannot save the position to {}", path.display());
    if !is_present(path) {
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let mut file = new_file(dir.unwrap_or(Path::new("."))).with_context(failed)?;
        file.write_all(edited("", target, position)?.as_bytes())
            .with_context(failed)?;
        let is_new = publish(file, path).with_context(failed)?;
        ensure!(is_new, "{}: it was created just now", failed());
        return Ok(());
    }
    // If it is a link, it stays one.
    let real = fs::canonicalize(path).with_context(failed)?;
    let permissions = fs::metadata(&real).with_context(failed)?.permissions();
    ensure!(
        !permissions.readonly(),
        "{}: the file is read-only",
        failed()
    );
    let old = fs::read_to_string(&real).with_context(failed)?;
    let new = edited(&old, target, position).with_context(failed)?;
    if new == old {
        return Ok(());
    }
    let dir = real
        .parent()
        .context("the settings file has no directory")?;
    (|| {
        let mut file = new_file(dir)?;
        file.write_all(new.as_bytes())?;
        file.as_file().set_permissions(permissions)?;
        file.as_file().sync_all()?;
        file.persist(&real).map_err(|e| e.error)?;
        std::io::Result::Ok(())
    })()
    .with_context(failed)
}

/// The settings `text` with another position.
fn edited(text: &str, target: Target, position: Position) -> Result<String> {
    let mut expected = Config::parse(text)?;
    target.set_position(&mut expected, position);

    // toml_edit's own message would quote the file.
    let mut document: DocumentMut = text
        .parse()
        .map_err(|_| anyhow!("the settings are not valid TOML"))?;
    let table = document
        .entry(target.table())
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .with_context(|| format!("{} is not a table", target.table()))?;
    set(table, "position_x", rounded(position.x).into());
    let y = match position.y {
        Vertical::At(y) => rounded(y).into(),
        Vertical::Margin(_) => MARGIN_TOP.into(),
    };
    set(table, "position_y", y);
    let mut new = document.to_string();

    // toml_edit writes line ends of its own kind and no byte order mark.
    let lines = text.matches('\n').count();
    if lines > 0 && text.matches("\r\n").count() == lines {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    const MARK: char = '\u{feff}';
    if text.starts_with(MARK) && !new.starts_with(MARK) {
        new.insert(0, MARK);
    }
    // Better no change than a wrong one.
    ensure!(
        Config::parse(&new).is_ok_and(|new| new == expected),
        "the settings file is too unusual to change it safely; set {0}.position_x and {0}.position_y by hand",
        target.table()
    );
    Ok(new)
}

/// Keeps the comment behind an old value.
fn set(table: &mut dyn TableLike, key: &str, mut value: Value) {
    match table.get_mut(key) {
        Some(Item::Value(old)) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        _ => {
            table.insert(key, Item::Value(value));
        }
    }
}

/// Notices new positions in the settings file while airsub runs. There is no thread and no timer: it looks when asked,
/// which is when there is something to draw anyway.
pub struct Watch {
    path: PathBuf,
    seen: Option<(SystemTime, u64)>,
}

impl Watch {
    /// Changes from now on count.
    pub fn new(path: PathBuf) -> Self {
        let seen = Self::look(&path);
        Self { path, seen }
    }

    fn look(path: &Path) -> Option<(SystemTime, u64)> {
        let file = fs::metadata(path).ok()?;
        Some((file.modified().ok()?, file.len()))
    }

    /// The settings, if the file changed. Only the positions are meant to be used: the rest needs a new start.
    pub fn changed(&mut self) -> Option<Config> {
        let now = Self::look(&self.path)?; // keeps the last positions if the file is gone
        if self.seen.replace(now) == Some(now) {
            return None;
        }
        let config = fs::read_to_string(&self.path)
            .map_err(anyhow::Error::from)
            .and_then(|text| Config::parse(&text));
        match config {
            Ok(config) => Some(config),
            Err(e) => {
                log::warn!(
                    "keeping the positions, as {} changed but cannot be used: {e:#}",
                    self.path.display()
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Position {
        Position {
            x,
            y: Vertical::At(y),
        }
    }

    #[test]
    fn any_box_is_inside_and_edges_stay_edges() {
        let frame = (1920, 1080);
        for image in [(1, 1), (400, 100), (1919, 1080), (1920, 300), (5000, 5000)] {
            for x in [0.0, 0.3, 0.5, 1.0] {
                for y in [0.0, 0.7, 1.0] {
                    let (left, top) = at(x, y).origin(frame, image, 1.0);
                    assert!(left + image.0.min(frame.0) <= frame.0);
                    assert!(top + image.1.min(frame.1) <= frame.1);
                }
            }
            let (left, top) = at(1.0, 1.0).origin(frame, image, 1.0);
            assert_eq!(left, frame.0.saturating_sub(image.0));
            assert_eq!(top, frame.1.saturating_sub(image.1));
        }
        assert_eq!(at(0.5, 0.5).origin((100, 100), (20, 10), 2.0), (40, 45));
    }

    #[test]
    fn margins_scale_and_stay_inside() {
        let margin = Position {
            x: 0.5,
            y: Vertical::Margin(24.0),
        };
        assert_eq!(margin.origin((1000, 800), (801, 60), 1.0), (99, 24));
        assert_eq!(margin.origin((2000, 1600), (1600, 60), 1.5), (200, 36));
        assert_eq!(margin.origin((100, 50), (80, 40), 1.0), (10, 10));
    }

    const MINE: &str = "\
# My settings
[asr]   # recognition
threads = 3

[overlay]
max_lines = 3 # three
# where
position_x = 0.25   # a quarter
# end of the overlay

[style]
font_size   = 40.0
";

    #[test]
    fn only_the_position_changes() {
        let new = edited(MINE, Target::Screen, at(0.123_456, 1.0)).unwrap();
        let expected = MINE.replace(
            "position_x = 0.25   # a quarter\n",
            "position_x = 0.1235   # a quarter\nposition_y = 1.0\n",
        );
        assert_eq!(new, expected);
        // Again, now that both are there, and back to the margin.
        let back = Target::Screen.default_position(&Config::default());
        let new = edited(&new, Target::Screen, back).unwrap();
        let expected = MINE.replace(
            "position_x = 0.25   # a quarter\n",
            "position_x = 0.5   # a quarter\nposition_y = \"margin_top\"\n",
        );
        assert_eq!(new, expected);
        // A section that was not there comes at the end.
        let new = edited(MINE, Target::Camera, at(0.0, 0.5)).unwrap();
        let section = "\n[camera]\nposition_x = 0.0\nposition_y = 0.5\n";
        assert_eq!(new, format!("{MINE}{section}"));
    }

    #[test]
    fn the_targets_are_independent() {
        let text = edited("", Target::Screen, at(0.1, 0.2)).unwrap();
        let text = edited(&text, Target::Camera, at(0.3, 0.4)).unwrap();
        let config = Config::parse(&text).unwrap();
        assert_eq!(Target::Screen.position(&config), at(0.1, 0.2));
        assert_eq!(Target::Camera.position(&config), at(0.3, 0.4));
    }

    #[test]
    fn other_ways_to_write_the_same_settings_work() {
        for text in [
            "",
            "overlay.max_lines = 3",
            "overlay = { max_lines = 3, position_y = \"margin_top\" }\n",
            "[overlay]",
            "# only a comment",
            "[style]\r\nfont_size = 20.0 # big\r\n\r\n[overlay]\r\nmax_lines = 3\r\n",
            "\u{feff}[overlay]\nmax_lines = 3\n",
            include_str!("../config.example.toml"),
        ] {
            let new = edited(text, Target::Screen, at(0.75, 0.5)).unwrap();
            let mut expected = Config::parse(text).unwrap();
            expected.overlay.position_x = 0.75;
            expected.overlay.position_y = Some(0.5);
            assert_eq!(Config::parse(&new).unwrap(), expected, "{new}");
            assert_eq!(text.contains('\r'), new.contains('\r'));
            assert!(!new.replace("\r\n", "").contains('\r'));
            assert_eq!(text.contains('\u{feff}'), new.contains('\u{feff}'));
            for line in text.lines().filter(|l| l.contains('#')) {
                assert!(new.contains(line), "{line}");
            }
        }
    }

    #[test]
    fn saving_replaces_the_file_in_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.toml");
        save(&path, Target::Camera, at(0.25, 0.75)).unwrap();
        let config = Config::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(config.camera.position(), at(0.25, 0.75));

        fs::write(&path, MINE).unwrap();
        save(&path, Target::Screen, at(0.25, 0.75)).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("0.75"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn broken_settings_are_left_alone_and_not_quoted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.toml");
        for text in ["[overlay\nhunter2", "[overlay]\nhunter = 2"] {
            fs::write(&path, text).unwrap();
            let error = save(&path, Target::Screen, at(0.5, 0.5)).unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("my.toml") && error.contains("line "));
            assert!(!error.contains("hunter2"), "{error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_permissions_survive() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.toml"), dir.path().join("link.toml"));
        fs::write(&real, MINE).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&real, &link).unwrap();
        save(&link, Target::Screen, at(0.5, 0.5)).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(fs::read_to_string(&real).unwrap().contains("position_y"));
        let mode = fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        fs::set_permissions(&real, fs::Permissions::from_mode(0o400)).unwrap();
        let error = save(&link, Target::Screen, at(0.1, 0.1)).unwrap_err();
        assert!(error.to_string().contains("read-only"), "{error}");
    }

    #[test]
    fn a_running_airsub_sees_saved_positions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my.toml");
        let mut watch = Watch::new(path.clone());
        assert!(watch.changed().is_none());
        save(&path, Target::Screen, at(0.25, 0.5)).unwrap();
        let config = watch.changed().unwrap();
        assert_eq!(config.overlay.position(), at(0.25, 0.5));
        assert!(watch.changed().is_none());
        // Neither a broken nor a missing file moves anything.
        fs::write(&path, "[overlay").unwrap();
        assert!(watch.changed().is_none());
        fs::remove_file(&path).unwrap();
        assert!(watch.changed().is_none());
        fs::write(&path, "[overlay]\nposition_x = 1.0").unwrap();
        assert_eq!(watch.changed().unwrap().overlay.position_x, 1.0);
    }
}
