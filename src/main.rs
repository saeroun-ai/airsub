use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};

use airsub::camera::{self, Captions};
use airsub::config::{Backend, CameraConfig, Config, OutputConfig, Provider};
use airsub::events::{AppEvent, Mailbox};
use airsub::overlay::{self, Controller};
use airsub::paths::{Kind, Layout};
use airsub::pipeline::Pipeline;
use airsub::position::{Target, Watch};
use airsub::render::Renderer;
use airsub::translate::{self, TranslateWorker};
use airsub::{asr, audio, demo, editor, models};

const FILES: &str = "\
Files, in .airsub in your home directory (%USERPROFILE%\\.airsub on Windows):
  config.toml   settings, created on the first start
  models/asr/   recognition models, by default ko.tzf
  models/vad/   voice detection model, silero_vad.onnx

Start with `airsub models download ko`. Nothing is downloaded without that command.";

const NOTICE: &str = "\
Copyright (c) 2026 airsub contributors
License GPL-3.0-or-later: this is free software. You may change and redistribute it under
these terms. There is NO WARRANTY, to the extent permitted by law.";

/// Live subtitles over everything on the screen, in a virtual camera, or both. Quit with Ctrl+C.
#[derive(Parser)]
#[command(version, after_help = format!("{FILES}\n\n{NOTICE} See --license."))]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Settings file [default: .airsub/config.toml in your home directory]
    #[arg(short, long, value_name = "FILE", global = true)]
    config: Option<PathBuf>,
    /// Show scripted subtitles: needs no microphone, models or network
    #[arg(long)]
    demo: bool,
    /// List microphones and quit
    #[arg(long, conflicts_with = "demo")]
    list_devices: bool,
    /// List cameras and quit
    #[arg(long, conflicts_with_all = ["demo", "list_devices"])]
    list_cameras: bool,
    /// Microphone, an id or part of a name from --list-devices, instead of audio.device
    #[arg(long, value_name = "MICROPHONE", conflicts_with = "demo")]
    audio_device: Option<String>,
    /// Where the subtitles go, instead of [output] in the settings
    #[arg(long, value_enum)]
    output: Option<Output>,
    /// Camera, an id or name from --list-cameras, `default`, or `test` for a test picture without a camera
    #[arg(long, value_name = "CAMERA")]
    camera_device: Option<String>,
    /// Virtual camera to write to: `auto`; on Linux `v4l2` (the default), `pipewire`, `v4l2+pipewire` for one program
    /// of each kind at the same time, or /dev/videoN; on Windows `mf` (the default on Windows 11) or `directshow`
    #[arg(long, value_name = "CAMERA")]
    camera_output: Option<String>,
    /// Monitor for the overlay, its number from 0 or part of its name, instead of overlay.monitor
    #[arg(long, value_name = "MONITOR")]
    monitor: Option<String>,
    /// Print the license and the origin of the speech recognition, and quit
    #[arg(long)]
    license: bool,
    /// How to draw the overlay, instead of overlay.backend in the settings
    #[arg(long, value_enum)]
    backend: Option<Backend>,
    /// Quit by itself after this time
    #[arg(long, value_name = "SECONDS")]
    exit_after: Option<u32>,
    /// Print more about what is going on. Never prints subtitles or keys
    #[arg(short, long)]
    verbose: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Output {
    /// The overlay
    Screen,
    /// The virtual camera "AirSub Camera"
    Camera,
    Both,
}

#[derive(Subcommand)]
enum Command {
    /// Show or download recognition models
    #[command(subcommand)]
    Models(ModelsCommand),
    /// Choose the place of the subtitles by dragging them in a preview. Needs no microphone, camera or models
    Position {
        #[arg(value_enum)]
        target: Target,
    },
}

#[derive(Subcommand)]
enum ModelsCommand {
    /// Show the installed models and which ones the settings select. Works offline
    List,
    /// Download recognition models and the voice detection model they need. Never replaces a file
    Download {
        /// Name or language, such as ko, ja or en (en-es-it-pt). An unknown one lists them all
        #[arg(required = true, value_name = "MODEL")]
        models: Vec<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_log(cli.verbose);
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("airsub: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<()> {
    // Before anything that reads settings or creates directories.
    if cli.license {
        return print_license();
    }
    if let Some(command) = &cli.command {
        let name = match command {
            Command::Models(_) => "models",
            Command::Position { .. } => "position",
        };
        ensure!(
            !cli.has_run_options(),
            "`airsub {name}` takes no other options than --config and --verbose"
        );
        return match command {
            Command::Models(command) => run_models(command, cli.config.as_deref()),
            Command::Position { target } => run_editor(*target, cli.config.as_deref()),
        };
    }
    if cli.list_devices {
        let devices = audio::list_devices()?;
        if devices.is_empty() {
            println!("no microphones found");
        }
        for device in devices {
            println!("{device}");
        }
        return Ok(());
    }
    if cli.list_cameras {
        let cameras = camera::list()?;
        if cameras.is_empty() {
            println!("no cameras found");
        }
        for camera in cameras {
            println!("{camera}");
        }
        return Ok(());
    }

    let layout = Layout::discover()?;
    prepare(&layout);
    let watch = Watch::new(layout.config_in_use(cli.config.as_deref()));
    let mut config = Config::load(cli.config.as_deref(), &layout)?;
    cli.override_settings(&mut config)?;
    if !cli.demo {
        mention_old_places(&layout, cli.config.is_none(), &config);
    }
    let mailbox = Arc::new(Mailbox::default());
    quit_on_signal(mailbox.clone())?;

    // Everything that can be wrong with the settings shows up before there is a window. The workers stop when these go
    // out of scope, the last one first.
    let mut _translator = None;
    let _recognizer;
    let _demo;
    if cli.demo {
        let pause = config.overlay.hold() + config.overlay.fade() + Duration::from_secs(1);
        _demo = demo::spawn(mailbox.clone(), pause)?;
    } else {
        let name = |name: &str| std::env::var(name).ok();
        if let Some(translator) = translate::build(&config.translate, name)? {
            let settings = translate::Settings::new(&config.translate, config.overlay.max_lines);
            let ui = mailbox.clone();
            _translator = Some(TranslateWorker::spawn(
                translator,
                settings,
                move |event| {
                    ui.post(AppEvent::Subtitle(event));
                },
            )?);
        }
        let sender = _translator.as_ref().and_then(TranslateWorker::sender);
        let mut pipeline = Pipeline::new(mailbox.clone(), sender);
        let ui = mailbox.clone();
        _recognizer = asr::spawn(
            &config,
            move |event| {
                pipeline.on_asr(event);
            },
            move |message| ui.post(AppEvent::Fatal(message)),
        )?;
    }

    let renderer = Renderer::new(config.style.clone(), config.font_locale())?;
    let exit_at = cli
        .exit_after
        .map(|s| Instant::now() + Duration::from_secs(s.into()));
    let mut controller =
        Controller::new(mailbox.clone(), renderer, &config.overlay, exit_at).with_watch(watch);
    // Last, so that no camera is switched on for a start that fails anyway.
    let _camera;
    if config.output.camera {
        let captions = Arc::new(Captions::default());
        controller = controller.with_camera(&config.camera, captions.clone());
        _camera = camera::spawn(&config.camera, captions, move |message| {
            mailbox.post(AppEvent::Fatal(message));
        })?;
    }
    if config.output.screen {
        overlay::run(config.overlay.backend, &config.overlay, controller)
    } else {
        overlay::run_headless(controller)
    }
}

impl Cli {
    /// Whether there are options that only make sense for showing subtitles.
    fn has_run_options(&self) -> bool {
        self.demo
            || self.list_devices
            || self.list_cameras
            || self.audio_device.is_some()
            || self.output.is_some()
            || self.camera_device.is_some()
            || self.camera_output.is_some()
            || self.monitor.is_some()
            || self.backend.is_some()
            || self.exit_after.is_some()
    }

    /// Puts the options in the place of the settings, and checks that what comes out makes sense.
    fn override_settings(&self, config: &mut Config) -> Result<()> {
        if let Some(output) = self.output {
            config.output = OutputConfig {
                screen: matches!(output, Output::Screen | Output::Both),
                camera: matches!(output, Output::Camera | Output::Both),
            };
        }
        let output = config.output;
        ensure!(
            output.screen || output.camera,
            "there is no output: set output.screen or output.camera to true, or use --output"
        );
        for (name, is_given) in [
            ("--camera-device", self.camera_device.is_some()),
            ("--camera-output", self.camera_output.is_some()),
        ] {
            ensure!(
                output.camera || !is_given,
                "{name} needs the camera, which is off: add --output camera or --output both"
            );
        }
        for (name, is_given) in [
            ("--monitor", self.monitor.is_some()),
            ("--backend", self.backend.is_some()),
        ] {
            ensure!(
                output.screen || !is_given,
                "{name} needs the overlay, which is off: add --output screen or --output both"
            );
        }

        let replace = |setting: &mut String, option: &Option<String>| {
            if let Some(value) = option {
                setting.clone_from(value);
            }
        };
        replace(&mut config.audio.device, &self.audio_device);
        replace(&mut config.overlay.monitor, &self.monitor);
        replace(&mut config.camera.output, &self.camera_output);
        replace(&mut config.camera.device, &self.camera_device);
        if let Some(backend) = self.backend {
            config.overlay.backend = backend;
        }
        if self.demo
            && output.camera
            && self.camera_device.is_none()
            && config.camera.device != CameraConfig::TEST_DEVICE
        {
            log::info!(
                "the demo shows a test picture instead of your camera; to use it, add --camera-device {}",
                CameraConfig::DEFAULT_DEVICE
            );
            config.camera.device = CameraConfig::TEST_DEVICE.into();
        }
        config.validate()?;

        if !self.demo && config.translate.provider == Provider::None {
            for (name, is_on, shows_original) in [
                ("overlay", output.screen, config.overlay.show_original),
                ("camera", output.camera, config.camera.show_original),
            ] {
                ensure!(
                    !is_on || shows_original,
                    "{name}.show_original is false, but there is no translation to show instead: set translate.provider, \
                     or {name}.show_original to true"
                );
            }
        }
        Ok(())
    }
}

fn run_editor(target: Target, config: Option<&Path>) -> Result<()> {
    let layout = Layout::discover()?;
    prepare(&layout);
    let path = layout.config_in_use(config);
    let config = Config::load(config, &layout)?;
    match editor::run(target, &config, &path)? {
        Some(_) => println!("saved the position to {}", path.display()),
        None => println!("nothing was changed"),
    }
    Ok(())
}

fn print_license() -> Result<()> {
    let text = format!(
        "\
airsub {version}
{NOTICE}
Source code: {repository}

airsub contains tinyasr, also under GPL-3.0-or-later: https://github.com/dkaraush/tinyasr
`airsub models download` gets these from https://github.com/saeroun-ai/tinyasr:
  - recognition models, under GPL-3.0-or-later like tinyasr
  - Silero VAD (https://github.com/snakers4/silero-vad), under the MIT license at the end
Release archives list all other components in THIRD-PARTY-NOTICES.txt.

{rule}

{gpl}
{rule}
Silero VAD

{silero}
",
        version = env!("CARGO_PKG_VERSION"),
        repository = env!("CARGO_PKG_REPOSITORY"),
        rule = "=".repeat(80),
        gpl = include_str!("../LICENSE"),
        silero = include_str!("../LICENSES/Silero-VAD-MIT.txt"),
    );
    match io::stdout().write_all(text.as_bytes()) {
        // Such as when it is piped to `head`.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.context("cannot print the license"),
    }
}

fn run_models(command: &ModelsCommand, config: Option<&Path>) -> Result<()> {
    if let ModelsCommand::Download { models } = command {
        models::check_names(models)?;
    }
    let layout = Layout::discover()?;
    prepare(&layout);
    match command {
        ModelsCommand::List => print!("{}", models::list(&layout, config)?),
        ModelsCommand::Download { models } => models::download(&layout, config, models)?,
    }
    Ok(())
}

/// Without the directories, airsub can still run: the settings and models may be elsewhere.
fn prepare(layout: &Layout) {
    match layout.prepare() {
        Ok(Some(config)) => log::info!("created the settings file {}", config.display()),
        Ok(None) => {}
        Err(e) => log::warn!("{e:#}"),
    }
}

/// Files that an older version left where they are no longer expected are used, but not without saying so.
fn mention_old_places(layout: &Layout, is_default: bool, config: &Config) {
    let path = layout.config_in_use(None);
    if is_default && path != layout.config_file() {
        log::info!(
            "using the settings of an older version, {}; the new place is {} (see README)",
            path.display(),
            layout.config_file().display()
        );
    }
    for (kind, model) in [
        (Kind::Asr, &config.asr.model),
        (Kind::Vad, &config.asr.vad_model),
    ] {
        if layout.old_default(kind).as_ref() == Some(model) {
            log::info!(
                "using the model of an older version, {}; the new place is {} (see README)",
                model.display(),
                layout.models(kind).display()
            );
        }
    }
}

/// The overlay cannot be clicked or focused, and the camera has no window at all, so signals are how to end it. A second one does not wait.
fn quit_on_signal(mailbox: Arc<Mailbox>) -> Result<()> {
    let asked = AtomicBool::new(false);
    ctrlc::set_handler(move || {
        if asked.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
        mailbox.post(AppEvent::Quit);
    })
    .context("cannot handle Ctrl+C")
}

/// Prints messages of this program only: at higher levels, HTTP libraries log what they send.
struct Log;

impl log::Log for Log {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().split("::").next() == Some("airsub")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let level = record.level().as_str().to_lowercase();
            eprintln!("airsub: {level}: {}", record.args());
        }
    }

    fn flush(&self) {}
}

fn init_log(verbose: bool) {
    let level = if verbose {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };
    if log::set_logger(&Log).is_ok() {
        log::set_max_level(level);
    }
}
