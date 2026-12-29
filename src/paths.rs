//! Where airsub keeps its files: `.airsub` in the home directory, the same on every system. Versions before that used the
//! system's own configuration and data directories. What is still there keeps working and is never moved or changed.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use directories::{BaseDirs, ProjectDirs};
use tempfile::NamedTempFile;

const DEFAULT_CONFIG: &str = include_str!("../config.example.toml");

/// Start of the names of files that are still being written.
pub const UNFINISHED: &str = ".airsub-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Asr,
    Vad,
}

impl Kind {
    /// The model that is used if the settings name none.
    pub fn default_name(self) -> &'static str {
        match self {
            Self::Asr => "ko.tzf",
            Self::Vad => "silero_vad.onnx",
        }
    }

    /// What the default was called before `.airsub`. The recognizer's model could be of any language.
    fn old_name(self) -> &'static str {
        match self {
            Self::Asr => "model.tzf",
            Self::Vad => "silero_vad.onnx",
        }
    }
}

/// Directories of versions before `.airsub`.
#[derive(Clone, Debug)]
pub struct OldPlaces {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Layout {
    root: PathBuf,
    old: Option<OldPlaces>,
}

impl Layout {
    /// The directories of the current user. Does not touch the disk.
    pub fn discover() -> Result<Self> {
        let home = env_dir("USERPROFILE")
            .or_else(|| BaseDirs::new().map(|d| d.home_dir().to_path_buf()))
            .filter(|home| home.is_absolute())
            .context("cannot find your home directory: set HOME (USERPROFILE on Windows)")?;
        let old = ProjectDirs::from("ai", "saeroun", "airsub").map(|dirs| {
            match env_dir("APPDATA").map(|roaming| roaming.join(dirs.project_path())) {
                Some(dir) => OldPlaces {
                    config_dir: dir.join("config"),
                    data_dir: dir.join("data"),
                },
                None => OldPlaces {
                    config_dir: dirs.config_dir().into(),
                    data_dir: dirs.data_dir().into(),
                },
            }
        });
        Ok(Self::new(home.join(".airsub"), old))
    }

    pub fn new(root: PathBuf, old: Option<OldPlaces>) -> Self {
        Self { root, old }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn models(&self, kind: Kind) -> PathBuf {
        self.root.join("models").join(match kind {
            Kind::Asr => "asr",
            Kind::Vad => "vad",
        })
    }

    /// The settings file of an older version, if there is one.
    pub fn old_config(&self) -> Option<PathBuf> {
        let path = self.old.as_ref()?.config_dir.join("config.toml");
        is_present(&path).then_some(path)
    }

    /// Where an older version looked for its models.
    pub fn old_models(&self) -> Option<PathBuf> {
        Some(self.old.as_ref()?.data_dir.join("models"))
    }

    /// The default model of an older version, if it is there.
    pub fn old_default(&self, kind: Kind) -> Option<PathBuf> {
        let path = self.old_models()?.join(kind.old_name());
        path.is_file().then_some(path)
    }

    /// Creates the directories, and a settings file if there is none, neither here nor from an older version: that one
    /// would no longer be read. Changes nothing that exists. Returns the settings file if it is new.
    pub fn prepare(&self) -> Result<Option<PathBuf>> {
        let models = self.root.join("models");
        for dir in [
            self.models(Kind::Asr),
            self.models(Kind::Vad),
            models.join("translate"),
            self.root.join("cache"),
        ] {
            fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let path = self.config_file();
        if is_present(&path) || self.old_config().is_some() {
            return Ok(None);
        }
        let created = (|| {
            let mut file = new_file(&self.root)?;
            file.write_all(self.default_config().as_bytes())?;
            publish(file, &path)
        })()
        .with_context(|| format!("cannot create {}", path.display()))?;
        Ok(created.then_some(path))
    }

    /// The example, except that models which are already in use at the old location stay in use.
    fn default_config(&self) -> String {
        let mut text = DEFAULT_CONFIG.to_string();
        for (kind, key) in [(Kind::Asr, "model"), (Kind::Vad, "vad_model")] {
            if self.old_default(kind).is_some() {
                let line = format!("{key} = \"{}\"", kind.default_name());
                text = text.replacen(&line, &format!("{key} = \"\""), 1);
            }
        }
        text
    }

    /// The settings file to read: the one asked for, or else the usual one, or else that of an older version.
    pub fn config_in_use(&self, asked: Option<&Path>) -> PathBuf {
        if let Some(path) = asked {
            return path.into();
        }
        let path = self.config_file();
        if is_present(&path) {
            return path;
        }
        self.old_config().unwrap_or(path)
    }

    /// The file that the setting `value` in the settings file `config` means.
    ///
    /// - Nothing: the default model of an older version if it is there, because that is what it meant then.
    /// - Just a name: a model in the directory for its kind.
    /// - Anything else: a path, relative to the directory of `config`.
    ///
    /// A name used to be relative to `config` as well. That still counts if there is no such model in the directory, and
    /// always in the settings of an older version.
    pub fn resolve(&self, kind: Kind, value: &Path, config: &Path) -> PathBuf {
        if value.as_os_str().is_empty() {
            return self
                .old_default(kind)
                .unwrap_or_else(|| self.models(kind).join(kind.default_name()));
        }
        let beside = config.parent().unwrap_or(Path::new(".")).join(value);
        let mut parts = value.components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return beside;
        }
        let managed = self.models(kind).join(value);
        let is_old = self.old_config().is_some_and(|old| old == config);
        if (is_old || !is_present(&managed)) && beside.is_file() {
            beside
        } else {
            managed
        }
    }
}

/// A directory that Windows names in an environment variable. The `directories` crate does not read those.
fn env_dir(name: &str) -> Option<PathBuf> {
    let dir = cfg!(windows).then(|| std::env::var_os(name))?;
    dir.map(PathBuf::from).filter(|dir| dir.is_absolute())
}

/// Whether there is anything at `path`, even something unreadable or a link to nowhere: it must not be written over.
pub fn is_present(path: &Path) -> bool {
    !matches!(
        fs::symlink_metadata(path),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
    )
}

/// A file under a temporary name in `dir`, deleted when dropped, for [`publish`].
pub fn new_file(dir: &Path) -> std::io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(UNFINISHED).suffix(".part");
    // Like any other new file. The default is private to the user.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(dir)
}

/// Gives a complete file its name, in one step. False: something has that name already, and is left alone.
pub fn publish(file: NamedTempFile<File>, path: &Path) -> std::io::Result<bool> {
    file.as_file().sync_all()?;
    match file.persist_noclobber(path) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    struct Home {
        dir: tempfile::TempDir,
        layout: Layout,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let old = OldPlaces {
                config_dir: dir.path().join("old-config"),
                data_dir: dir.path().join("old-data"),
            };
            let layout = Layout::new(dir.path().join(".airsub"), Some(old));
            Self { dir, layout }
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn load(&self) -> Config {
            Config::load(None, &self.layout).unwrap()
        }

        fn managed(&self, name: &str) -> PathBuf {
            self.dir.path().join(".airsub/models").join(name)
        }
    }

    #[test]
    fn first_start_creates_everything_once() {
        let home = Home::new();
        let config = home.layout.prepare().unwrap().unwrap();
        assert_eq!(config, home.dir.path().join(".airsub/config.toml"));
        assert_eq!(fs::read_to_string(&config).unwrap(), DEFAULT_CONFIG);
        for dir in ["models/asr", "models/vad", "models/translate", "cache"] {
            let dir = home.dir.path().join(".airsub").join(dir);
            assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        }
        // Nothing temporary is left.
        let root = home.dir.path().join(".airsub");
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);

        let loaded = home.load();
        assert_eq!(loaded.asr.model, home.managed("asr/ko.tzf"));
        assert_eq!(loaded.asr.vad_model, home.managed("vad/silero_vad.onnx"));

        fs::write(&config, "# mine").unwrap();
        assert_eq!(home.layout.prepare().unwrap(), None);
        assert_eq!(fs::read_to_string(&config).unwrap(), "# mine");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nowhere_is_not_replaced() {
        let home = Home::new();
        fs::create_dir(home.dir.path().join(".airsub")).unwrap();
        let config = home.layout.config_file();
        std::os::unix::fs::symlink(home.dir.path().join("unplugged"), &config).unwrap();
        assert_eq!(home.layout.prepare().unwrap(), None);
        assert!(!home.dir.path().join("unplugged").exists());
        assert!(Config::load(None, &home.layout).is_err());
    }

    #[test]
    fn old_settings_stay_in_use_and_keep_their_meaning() {
        let home = Home::new();
        let text = "[asr]\nmodel = \"mine/a.tzf\"\nvad_model = \"v.onnx\"";
        let config = home.write("old-config/config.toml", text);
        let vad = home.write("old-config/v.onnx", "old");
        // Even if there is a model of the same name now.
        home.write(".airsub/models/vad/v.onnx", "new");
        assert_eq!(home.layout.prepare().unwrap(), None);
        assert!(!home.layout.config_file().exists());
        assert_eq!(home.layout.config_in_use(None), config);
        let loaded = home.load();
        assert_eq!(
            loaded.asr.model,
            home.dir.path().join("old-config").join("mine/a.tzf")
        );
        assert_eq!(loaded.asr.vad_model, vad);
        assert_eq!(fs::read_to_string(&config).unwrap(), text);

        // Once there are new settings, those count.
        home.write(".airsub/config.toml", "");
        assert_eq!(home.layout.config_in_use(None), home.layout.config_file());
    }

    #[test]
    fn old_default_models_stay_in_use_under_their_own_name() {
        let home = Home::new();
        let model = home.write("old-data/models/model.tzf", "which language?");
        let config = home.layout.prepare().unwrap().unwrap();
        let text = fs::read_to_string(&config).unwrap();
        assert!(text.contains("\nmodel = \"\""), "{text}");
        assert!(text.contains("\nvad_model = \"silero_vad.onnx\""), "{text}");
        // Also after the download of another model.
        home.write(".airsub/models/asr/ko.tzf", "Korean");
        assert_eq!(home.load().asr.model, model);
        assert_eq!(fs::read_to_string(&model).unwrap(), "which language?");
        // Asking for Korean never gives the unknown one.
        fs::remove_file(home.managed("asr/ko.tzf")).unwrap();
        fs::write(&config, "[asr]\nmodel = \"ko.tzf\"").unwrap();
        assert_eq!(home.load().asr.model, home.managed("asr/ko.tzf"));
    }

    #[test]
    fn names_and_paths() {
        let home = Home::new();
        let config = home.write("elsewhere/my.toml", "");
        let beside = config.parent().unwrap();
        let resolve = |value: &str| home.layout.resolve(Kind::Asr, Path::new(value), &config);
        assert_eq!(resolve(""), home.managed("asr/ko.tzf"));
        assert_eq!(resolve("ja.tzf"), home.managed("asr/ja.tzf"));
        for path in ["./ja.tzf", "sub/ja.tzf", "../ja.tzf"] {
            assert_eq!(resolve(path), beside.join(path));
        }
        let absolute = home.dir.path().join("a.tzf");
        assert_eq!(resolve(absolute.to_str().unwrap()), absolute);

        // Next to the settings only if there is no such model.
        home.write("elsewhere/ja.tzf", "");
        assert_eq!(resolve("ja.tzf"), beside.join("ja.tzf"));
        home.write(".airsub/models/asr/ja.tzf", "");
        assert_eq!(resolve("ja.tzf"), home.managed("asr/ja.tzf"));
    }

    #[test]
    fn publishing_never_replaces() {
        let home = Home::new();
        let taken = home.write("taken", "mine");
        let mut file = new_file(home.dir.path()).unwrap();
        file.write_all(b"other").unwrap();
        assert!(!publish(file, &taken).unwrap());
        assert_eq!(fs::read_to_string(&taken).unwrap(), "mine");
        assert_eq!(fs::read_dir(home.dir.path()).unwrap().count(), 1);
    }
}
