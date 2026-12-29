//! Startup problems end the program at once, with a message that says what to do. None of these gets as far as opening a
//! microphone or a window.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Runs airsub without a display or keys, in a home directory of its own.
fn airsub_in(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_airsub"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("roaming"))
        .output()
        .unwrap()
}

fn new_home() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

fn failure_in(home: &Path, args: &[&str]) -> String {
    let output = airsub_in(home, args);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    String::from_utf8(output.stderr).unwrap()
}

fn failure(args: &[&str]) -> String {
    failure_in(new_home().path(), args)
}

fn success_in(home: &Path, args: &[&str]) -> String {
    let output = airsub_in(home, args);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Where versions before `.airsub` kept their settings and data in such a home directory.
fn old_places(home: &Path) -> (PathBuf, PathBuf) {
    if cfg!(windows) {
        let dir = home.join("roaming").join("saeroun").join("airsub");
        (dir.join("config"), dir.join("data"))
    } else if cfg!(target_os = "macos") {
        let dir = home.join("Library/Application Support/ai.saeroun.airsub");
        (dir.clone(), dir)
    } else {
        (
            home.join(".config/airsub"),
            home.join(".local/share/airsub"),
        )
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn config(name: &str, text: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn help_and_version() {
    let home = new_home();
    let help = success_in(home.path(), &["--help"]);
    for option in [
        "--demo",
        "--list-devices",
        "--list-cameras",
        "--audio-device",
        "--output",
        "--camera-device",
        "--camera-output",
        "v4l2",
        "pipewire",
        "directshow",
        "--monitor",
        "position",
        "--backend",
        "--config",
        "--exit-after",
        "models",
        ".airsub",
        "--license",
        "Copyright (c) 2026 airsub contributors",
        "GPL-3.0-or-later",
        "NO WARRANTY",
        "redistribute",
    ] {
        assert!(help.contains(option), "{help}");
    }
    success_in(home.path(), &["--version"]);
    success_in(home.path(), &["models", "download", "--help"]);
    let help = success_in(home.path(), &["position", "--help"]);
    assert!(help.contains("screen") && help.contains("camera"), "{help}");
    // Asking does not create anything.
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn license_needs_no_working_settings() {
    let home = new_home();
    let settings = home.path().join(".airsub").join("config.toml");
    write(&settings, "not settings");
    let missing = home.path().join("missing.toml");
    for args in [
        &["--license"][..],
        &["--license", "--config", missing.to_str().unwrap()],
        &["--license", "--list-devices"],
        &["--license", "models", "list"],
    ] {
        let output = airsub_in(home.path(), args);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        for part in [
            "Copyright (c) 2026 airsub contributors",
            "NO WARRANTY",
            "https://github.com/saeroun-ai/airsub",
            "https://github.com/saeroun-ai/tinyasr",
            "https://github.com/snakers4/silero-vad",
            include_str!("../LICENSE"),
            include_str!("../LICENSES/Silero-VAD-MIT.txt"),
        ] {
            assert!(text.contains(part), "{args:?} does not print {part}");
        }
    }
    // Neither the other directories nor the missing file appeared.
    let parent = settings.parent().unwrap();
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
}

#[test]
fn first_start_creates_settings_that_later_ones_keep() {
    let home = new_home();
    let config = home.path().join(".airsub").join("config.toml");
    let error = failure_in(home.path(), &[]);
    assert!(error.contains(config.to_str().unwrap()), "{error}");
    let text = fs::read_to_string(&config).unwrap();
    assert_eq!(text, include_str!("../config.example.toml"));
    for dir in ["models/asr", "models/vad", "models/translate", "cache"] {
        let dir = home.path().join(".airsub").join(dir);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }

    fs::write(&config, "[asr]\nmodel = \"mine.tzf\"").unwrap();
    let error = failure_in(home.path(), &[]);
    let model = home.path().join(".airsub").join("models").join("asr");
    let model = model.join("mine.tzf");
    assert!(error.contains(model.to_str().unwrap()), "{error}");
    success_in(home.path(), &["models", "list"]);
    let kept = fs::read_to_string(&config).unwrap();
    assert_eq!(kept, "[asr]\nmodel = \"mine.tzf\"");
}

#[test]
fn models_are_listed_offline() {
    let home = new_home();
    let list = success_in(home.path(), &["models", "list"]);
    assert!(list.contains("none") && list.contains("models download ko"));
    assert!(home.path().join(".airsub").join("config.toml").is_file());

    let models = home.path().join(".airsub").join("models");
    write(&models.join("asr").join("my model.tzf"), "x");
    write(&models.join("vad").join("silero_vad.onnx"), "x");
    let list = success_in(home.path(), &["models", "list"]);
    assert!(list.contains("my model.tzf") && list.contains("silero_vad.onnx ("));

    // For the settings asked for, wherever the option is.
    let path = config("list.toml", "[asr]\nmodel = \"my model.tzf\"");
    let path = path.to_str().unwrap();
    for args in [
        ["--config", path, "models", "list"],
        ["models", "list", "--config", path],
    ] {
        let list = success_in(home.path(), &args);
        assert!(!list.contains("missing"), "{list}");
    }
}

#[test]
fn unknown_models_are_refused_before_anything_happens() {
    let home = new_home();
    for name in ["xx", "../ko", "https://example.com/ko.tzf"] {
        let error = failure_in(home.path(), &["models", "download", "ko", name]);
        assert!(
            error.contains(name) && error.contains("en-es-it-pt"),
            "{error}"
        );
    }
    let error = failure_in(home.path(), &["--demo", "models", "list"]);
    assert!(error.contains("--config"), "{error}");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn old_settings_and_models_are_used_in_place() {
    let home = new_home();
    let (old_config, old_data) = old_places(home.path());
    let old_config = old_config.join("config.toml");
    let model = old_data.join("models").join("model.tzf");
    write(&old_config, "[asr]\nthreads = 1");
    write(&model, "not a model");
    write(&model.with_file_name("silero_vad.onnx"), "not a model");
    let error = failure_in(home.path(), &[]);
    assert!(error.contains("cannot load the models"), "{error}");
    assert!(error.contains(old_config.to_str().unwrap()), "{error}");
    assert!(error.contains(model.to_str().unwrap()), "{error}");
    assert!(!home.path().join(".airsub").join("config.toml").exists());
    let list = success_in(home.path(), &["models", "list"]);
    assert!(list.contains("older version") && !list.contains("missing"));
    assert_eq!(
        fs::read_to_string(&old_config).unwrap(),
        "[asr]\nthreads = 1"
    );
    assert_eq!(fs::read_to_string(&model).unwrap(), "not a model");
}

#[test]
fn an_unusable_home_does_not_stop_other_settings() {
    let home = new_home();
    fs::write(home.path().join(".airsub"), "a file").unwrap();
    let model = config("elsewhere.tzf", "not a model");
    let text = format!("[asr]\nmodel = {model:?}\nvad_model = {model:?}");
    let path = config("elsewhere.toml", &text);
    let error = failure_in(home.path(), &["--config", path.to_str().unwrap()]);
    assert!(error.contains("cannot load the models"), "{error}");
}

#[test]
fn missing_models_are_explained() {
    let error = failure(&[]);
    assert!(
        error.contains("ko.tzf") && error.contains("airsub models download ko"),
        "{error}"
    );
    assert!(error.contains("--demo"), "{error}");
}

#[test]
fn relative_model_paths_start_at_the_config() {
    let path = config("relative.toml", "[asr]\nmodel = \"none/m.tzf\"");
    let error = failure(&["--config", path.to_str().unwrap()]);
    let expected = path.with_file_name("none").join("m.tzf");
    assert!(error.contains(expected.to_str().unwrap()), "{error}");
}

#[test]
fn damaged_models_are_explained() {
    let model = config("damaged.tzf", "not a model");
    let text = format!("[asr]\nmodel = {model:?}\nvad_model = {model:?}");
    let path = config("damaged.toml", &text);
    let error = failure(&["--config", path.to_str().unwrap()]);
    assert!(error.contains("cannot load the models"), "{error}");
}

#[test]
fn bad_config_names_file_and_key() {
    let path = config("bad.toml", "[overlay]\nmax_line = 3");
    let error = failure(&["--demo", "--config", path.to_str().unwrap()]);
    assert!(
        error.contains("bad.toml") && error.contains("max_line"),
        "{error}"
    );
}

#[test]
fn a_key_in_the_config_is_not_printed() {
    let path = config("key.toml", "[translate]\napi_key = \"hunter2\"");
    let error = failure(&["--demo", "--config", path.to_str().unwrap()]);
    assert!(
        error.contains("line 2") && error.contains("api_key_env"),
        "{error}"
    );
    assert!(!error.contains("hunter2"), "{error}");
}

#[test]
fn missing_key_is_noticed_before_anything_else() {
    let path = config("nokey.toml", "[translate]\nprovider = \"deepl\"");
    let error = failure(&["--config", path.to_str().unwrap()]);
    assert!(error.contains("DEEPL_API_KEY"), "{error}");
}

#[test]
fn outputs_that_make_no_sense_are_refused() {
    let none = config("none.toml", "[output]\nscreen = false");
    let error = failure(&["--demo", "--config", none.to_str().unwrap()]);
    assert!(error.contains("--output"), "{error}");
    for args in [
        &["--demo", "--camera-device", "test"][..],
        &["--demo", "--camera-output", "auto"],
        &["--demo", "--output", "screen", "--camera-device", "test"],
    ] {
        let error = failure(args);
        assert!(error.contains("--output camera"), "{error}");
    }
    for option in ["--monitor", "--backend"] {
        let error = failure(&["--demo", "--output", "camera", option, "auto"]);
        assert!(error.contains("--output screen"), "{error}");
    }
    let error = failure(&["--demo", "--output", "camera", "--camera-device", ""]);
    assert!(error.contains("camera.device"), "{error}");

    // Translations only, of a translator that is off.
    let text = "[camera]\nshow_original = false";
    let only = config("only.toml", text);
    let error = failure(&["--output", "camera", "--config", only.to_str().unwrap()]);
    assert!(error.contains("translate.provider"), "{error}");
}

#[test]
fn the_editor_takes_no_other_options_and_changes_nothing_when_it_fails() {
    let home = new_home();
    let error = failure_in(home.path(), &["--demo", "position", "screen"]);
    assert!(error.contains("airsub position"), "{error}");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    let path = config("broken.toml", "[overlay]\nposition_x = 7.0");
    let error = failure(&["position", "screen", "--config", path.to_str().unwrap()]);
    assert!(error.contains("overlay.position_x"), "{error}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_editor_needs_a_desktop() {
    let text = "[overlay]\nposition_x = 0.25 # mine\n";
    let path = config("editor.toml", text);
    for target in ["screen", "camera"] {
        let error = failure(&["position", target, "--config", path.to_str().unwrap()]);
        assert!(
            error.contains("desktop session") && error.contains("position_x"),
            "{error}"
        );
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
}

/// Neither the camera nor its absence may matter to somebody who did not ask for one.
#[cfg(target_os = "linux")]
#[test]
fn the_camera_does_not_need_a_display_and_the_overlay_not_a_camera() {
    // An output that cannot exist: this gets as far as the camera, past everything that needs a desktop.
    let args = [
        "--demo",
        "--output",
        "camera",
        "--camera-output",
        "/dev/null",
        "--exit-after",
        "20",
    ];
    let error = failure(&args);
    assert!(
        error.contains("camera") && !error.contains("DISPLAY"),
        "{error}"
    );
    assert!(error.contains("test picture"), "{error}");
    let error = failure(&["--demo"]);
    assert!(!error.contains("camera"), "{error}");
}

#[cfg(target_os = "linux")]
#[test]
fn no_display_is_explained() {
    let error = failure(&["--demo"]);
    assert!(
        error.contains("WAYLAND_DISPLAY") && error.contains("DISPLAY"),
        "{error}"
    );
    let error = failure(&["--demo", "--backend", "x11"]);
    assert!(error.contains("X11"), "{error}");
    let error = failure(&["--demo", "--backend", "wayland"]);
    assert!(error.contains("Wayland"), "{error}");
}
