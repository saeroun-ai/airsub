# Developing airsub

This guide is for people who build, test or change airsub. For everyday use, see the [user guide](../README.en.md). [`config.example.toml`](../config.example.toml) lists every setting with its default.

airsub is written in Rust. It draws its windows, text and backgrounds on the CPU and does not use a webview.

## Build from source

You need Rust 1.89 or later. The code uses edition 2024.

| System | Also needed |
| --- | --- |
| Fedora | `sudo dnf install gcc pkgconf-pkg-config alsa-lib-devel` |
| Ubuntu, Debian | `sudo apt install build-essential pkg-config libasound2-dev` |
| Windows | MSVC build tools with a Windows SDK, or MinGW-w64 |
| macOS | Xcode command line tools (`xcode-select --install`) |

```sh
cargo build --release --locked
```

The binary is `target/release/airsub`, or `target\release\airsub.exe` on Windows. With `--target`, it is in `target/<target>/release/` instead.

The PipeWire output on Linux loads its library at run time, so PipeWire is not needed to build or start airsub.

The unpacked source archive of a release includes its dependencies. There, `cargo build --frozen --release` works offline. [DISTRIBUTING.md](../DISTRIBUTING.md) describes how releases are made.

Korean and Japanese subtitles need fonts for those languages. Windows and macOS include them. On Linux, Noto Sans CJK is recommended.

### Icon

`build.rs` puts `assets/airsub.ico` into `airsub.exe` with the resource compiler of the toolchain. That is `rc.exe` from the Windows SDK or `windres` from MinGW-w64. To build for an MSVC target on another system, you need `llvm-rc`. If the resource compiler is missing, a debug build or `cargo check` only prints a warning, but a release build fails. Other targets need none of these tools.

The position editor shows the icon in its window on Windows and X11, and in the Dock on macOS. The overlay has no icon. The pictures are part of the program, so it needs no files next to it.

### Add airsub to the application menu on Linux

This is optional. On Wayland, the position editor only has its icon after this step. Run the commands in an unpacked Linux release. In a source tree, build airsub first and use `target/release/airsub` in the first command.

```sh
install -Dm755 airsub ~/.local/bin/airsub
install -Dm644 assets/airsub.desktop ~/.local/share/applications/airsub.desktop
install -Dm644 assets/airsub.svg ~/.local/share/icons/hicolor/scalable/apps/airsub.svg
```

`~/.local/bin` must be in the `PATH` of your desktop session. The menu entry runs airsub in a terminal, where `Ctrl+C` ends it. You may have to log in again before the entry and the icon appear. To undo this, delete the three files.

### Virtual camera

The virtual camera needs separate setup on each system.

- [Linux](camera-linux.md) uses v4l2loopback or PipeWire.
- [Windows](camera-windows.md) uses a DLL built from `native/windows`.
- [macOS](camera-macos.md) uses a signed camera extension built from `native/macos`.

## Run without hardware

The demo shows scripted subtitles. It needs no microphone, model or network, but the overlay needs a desktop session.

```sh
cargo run --locked --release -- --demo --output screen --exit-after 10
```

To check the virtual camera with a test picture instead of a real camera, set up the camera output first.

```sh
cargo run --locked --release -- --demo --output camera --camera-device test
```

With `--demo`, airsub uses the test picture even without `--camera-device test`. To combine the demo with a real camera, add `--camera-device default`.

The demo still reads your settings, and creates `.airsub` in your home directory if it is missing. Press `Ctrl+C` or send `SIGTERM` to quit. A second signal ends the program without waiting for a clean shutdown.

## Test

Run these from the repository root.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

These tests use no microphone, screen or external network, and leave your real home directory alone. Camera tests use generated pictures. The renderer tests need Korean and Japanese fonts.

### Native camera packages

The root app, `native/windows` and `native/macos` are independent Cargo packages. Each has its own `Cargo.lock`, and all three are under version control. Test a native package whenever you change it or a file it shares with airsub.

```sh
cargo test --locked --manifest-path native/windows/Cargo.toml --target-dir target/camera-windows
cargo test --locked --manifest-path native/macos/Cargo.toml --target-dir target/macos-camera
python3 -B -m unittest discover -s native/macos
```

These commands also run on Linux. On Windows, the first one covers more of the path that pictures take. The platform guides linked above have the matching clippy commands.

### Other targets

With the Rust targets installed, you can check the platform-specific code of the main package from another system.

```sh
cargo check --locked --target x86_64-pc-windows-gnu
cargo check --locked --target aarch64-apple-darwin
```

A successful check or cross build does not show that the program works on that system. Record the two results separately. The macOS camera has only been type-checked and unit-tested on Linux so far. Linking, signing, activation and picture delivery have not been tested on a Mac.

### Tests you run by hand

`cargo test` skips the following tests unless you ask for them.

```sh
# Writes target/render-preview.png and target/editor-*.png for you to look at.
cargo test --locked preview -- --ignored

# Checks that the X11 window appears, disappears and comes back. Needs Xvfb.
xvfb-run -a cargo test --locked x11_window -- --ignored

# Recognizes speech with downloaded models. The WAV file must be 16 kHz, mono, 16-bit.
AIRSUB_TEST_CONFIG=$PWD/config.toml AIRSUB_TEST_WAV=$PWD/speech.wav \
  cargo test --locked real_models -- --ignored --nocapture
```

`real_models` prints the recognized text, so keep private recordings out of shared logs. It also looks for models in your real `.airsub` directory. The `live_output` test sends pictures to a real virtual camera on Linux and is described in [camera-linux.md](camera-linux.md).

### Camera changes

Check these points in a program that receives the camera.

- [ ] The device list shows AirSub Camera as expected.
- [ ] The frames really change.
- [ ] The device is in the expected state after airsub ends.

The platform guides record what has been tested and what has not. If you use Wine, isolate `HOME`, `XDG_DATA_HOME` and `WINEPREFIX` together and turn off its desktop integration. Changing `WINEPREFIX` alone can still alter your file associations.

## Source layout

| Path | Contents |
| --- | --- |
| `src/main.rs` | Command line, order of startup, worker lifetimes |
| `src/config.rs` | Settings, defaults and validation |
| `src/paths.rs` | `.airsub`, old locations, model paths |
| `src/models.rs` | Model catalog, download and verification |
| `src/audio/` | Microphone capture, mono conversion and the resampler used by the ASR worker |
| `src/asr/` | ASR worker, resampling to 16 kHz, silence detection and tinyasr inference |
| `src/pipeline.rs`, `src/events.rs` | Sentence versions, events and the queue to the main thread |
| `src/translate/` | `Translator` trait, request handling, OpenAI-compatible services and DeepL |
| `src/subtitle.rs` | Sentences on the screen, pairing with translations, hold and fade times |
| `src/render/` | Text layout and drawing with cosmic-text and tiny-skia |
| `src/overlay/` | Shared `Controller` and a window for each platform |
| `src/camera/` | Virtual camera, with shared compositing and platform input and output |
| `src/position.rs` | Subtitle positions, saved to and reloaded from the settings file |
| `src/editor/` | Position editor window |
| `src/demo.rs` | Scripted subtitles for `--demo` |
| `tests/` | Command line tests, and translation tests with a local HTTP server |
| `native/windows/`, `native/macos/` | Camera components that other programs or the system load |
| `assets/` | Icon for each platform, Windows resource script and Linux desktop entry |
| `build.rs` | Puts the icon into `airsub.exe` |
| `scripts/package-release.py` | Release archives |

## How it works

```text
microphone (cpal)
  -> mono f32 blocks at the device rate      audio callback
  -> resample to 16 kHz (rubato)             airsub-asr thread
  -> silence gate, then tinyasr
  -> Pipeline
       |-> source text ------------> Mailbox -> SubtitleState -> Renderer    main thread
       |                                ^                          |-> overlay window
       '-> translator (optional) -------'                          '-> latest caption image
             airsub-translate thread                                         |
                                                                             v
camera or test picture (optional) -> newest frame ----------------------> compositor -> AirSub Camera
                                                                          airsub-camera thread
```

The audio callback and the main thread must never wait for recognition, a network response or space in a queue.

- **Audio.** The callback fills preallocated blocks with a combined capacity of about 5 seconds. If recognition falls further behind, the excess is dropped and a warning says how much was lost. If the microphone fails, airsub retries after 0.5 seconds and then at growing intervals of up to 15 seconds.
- **Recognition.** With the default `skip_silence = true`, only the voice detector runs during long pauses. When it hears speech, the recognizer also gets the 0.7 seconds before it. The gate closes after 5 seconds of silence.
- **Source text first.** `Pipeline` posts each text to the main thread before it hands the text to the translator. Neither step waits.
- **Matching translations.** Every version of a sentence has a `SegmentKey`. `id` identifies the sentence, and `rev` changes with every update. `SubtitleState` attaches a translation only if both match the sentence on the screen. A late translation of an older version is dropped. If an update leaves the text unchanged, an attached translation stays.
- **Drawing.** The renderer caches separate images for the overlay and the camera. An unchanged image is reused during the fade. Once it has faded out, the window is hidden and the main thread sleeps until there is new text.
- **Camera.** The virtual output is opened before the real camera, so a missing output never turns the camera on. The camera does not wait for recognition or translation. It drops old frames, keeps the newest and blends the finished caption image over the part it covers.

## Translation

Translation is off by default. The supported providers are `openai` (also for compatible servers such as llama.cpp and vLLM), `ollama` and `deepl`.

- By default, only final sentences are translated. With `partials = true`, a sentence that is still being spoken is also sent when it has not changed for `partial_debounce_ms`. New text cancels the previous request.
- At most `max_in_flight` final sentences are sent at the same time. Up to `overlay.max_lines` more wait, and the oldest is dropped first.
- A sentence whose translation fails or times out stays on the screen without one. Requests are not retried.
- HTTP 401, 402, 403 and DeepL's 456 mean that the key was refused or the quota is used up. airsub reports this once, cancels all requests and turns translation off until the next start. The source text continues.

The first request to Ollama can exceed the default timeout of 5 seconds while the model loads. Load it beforehand, for example with `ollama run gemma3:4b`, or raise `timeout_ms`.

### Add a provider

1. Add a variant to `Provider` in `src/config.rs`. The setting uses its lowercase name. Extend `Config::validate` if the provider has required settings, as `openai` and `ollama` have with `translate.model`.
2. Implement `Translator` in a new file in `src/translate/`. The existing providers share helpers for endpoints, authorization headers, bounded responses and cleaning up answers.
3. In `translate::build`, set the default address, the usual key variable and the official origins. Also construct the provider in the `match` at the end. Its last arm covers every other provider and creates `OpenAi`.
4. Return a `TranslateFuture` that resolves to `Result<String, TranslateError>`. Keep source text, keys and response bodies out of errors.
5. Extend `tests/translation.rs`, which talks to a local HTTP server. Cover the request, the answer, failures, and that a custom server does not get the official key. The tests in `src/translate/mod.rs` check which key variables are read.
6. Update `config.example.toml` and the user documentation. A test checks that the example file matches the defaults.

A translation failure must leave the original text visible for its normal display time.

## Overlay backends

`overlay.backend` and `--backend` choose a backend. With `auto`, airsub picks one for the system. Every backend must let clicks through, never take the focus and keep the alpha value of each pixel.

| Environment | Backend | Notes |
| --- | --- | --- |
| Windows | Layered window with `UpdateLayeredWindow` | Does not appear over games in exclusive full-screen mode. Use borderless windowed mode. |
| macOS | Non-activating `NSPanel` on all Spaces | When airsub is started from a terminal, the terminal app needs the microphone permission. |
| Wayland (KDE, Sway, Hyprland and others) | wlr-layer-shell | With fractional scaling, airsub draws at an integer scale and the compositor scales the image down. |
| GNOME on Wayland | X11 window through XWayland, chosen automatically | GNOME does not support layer-shell. |
| X11 | 32-bit ARGB window with softbuffer | Transparency needs a running compositor such as picom. airsub warns if there is none. |

The fallback to X11 applies only to `auto` and needs `DISPLAY` to be set.

### Why softbuffer is pinned

The overlay needs per-pixel transparency. The common softbuffer API reserves the top 8 bits of each pixel and does not promise to keep alpha. The X11 backend of version 0.4.8 passes pixel values unchanged to a 32-bit window, and the X11 overlay relies on that. `Cargo.toml` therefore pins `=0.4.8`. Before changing the version, read the softbuffer X11 backend again and check transparency on X11.

The other overlay backends use native paths that keep alpha. The position editor is an ordinary opaque window and uses softbuffer on every system.

## Settings and files

### Locations

Settings and models are in `~/.airsub`, or `%USERPROFILE%\.airsub` on Windows.

```text
.airsub/
├── config.toml              settings
├── models/
│   ├── asr/                 recognition models such as ko.tzf
│   ├── vad/                 voice detection model, silero_vad.onnx
│   └── translate/           empty, reserved
└── cache/                   empty, reserved
```

`airsub`, `airsub models` and `airsub position` create missing directories and a default settings file. They never replace an existing file. `--help`, `--version`, `--license`, `--list-devices` and `--list-cameras` create nothing. Ollama manages its own models.

### Which settings file is used

1. The file given with `--config`. It is an error if that file does not exist.
2. `.airsub/config.toml`.
3. The settings file of an older version, if there is one.
4. The built-in defaults.

Command line options override the settings for one run. Unknown keys and invalid values are errors.

### Which model file is used

`asr.model` and `asr.vad_model` follow the same rules.

| Value | File |
| --- | --- |
| Empty or left out | The default model of an older version if it exists, otherwise `ko.tzf` or `silero_vad.onnx` in `.airsub/models/` |
| A name such as `"ja.tzf"` | That file in `.airsub/models/asr/` or `vad/`. If it is not there, a file of that name next to the settings file. |
| A relative path such as `"./ja.tzf"` or `"models/ja.tzf"` | Relative to the settings file |
| An absolute path | That file |

For a plain name in an old settings file, the file next to it comes first. Models must be unpacked. If `asr.languages` names a language that the model does not have, airsub lists the available ones and quits.

### Older locations

| System | Old settings | Old model directory |
| --- | --- | --- |
| Linux | `~/.config/airsub/config.toml` | `~/.local/share/airsub/models` |
| macOS | `~/Library/Application Support/ai.saeroun.airsub/config.toml` | `~/Library/Application Support/ai.saeroun.airsub/models` |
| Windows | `%APPDATA%\saeroun\airsub\config\config.toml` | `%APPDATA%\saeroun\airsub\data\models` |

airsub uses old files where they are and says so at startup. It never moves or deletes them. The only change it can make is to the position settings, when you save in `airsub position`.

- If only the old settings exist, airsub reads them and does not create new ones. If both exist, it reads only the new file.
- The old default models are `model.tzf` and `silero_vad.onnx`. If one exists when airsub creates new settings, the matching setting is `""` so that the model stays in use. airsub does not guess the language of `model.tzf`.

To move to the new location, copy the settings to `.airsub/config.toml` and the models to `.airsub/models/asr/` and `.airsub/models/vad/`. Then set `model = "model.tzf"` and `vad_model = "silero_vad.onnx"`. Relative paths start at the settings file, so adjust any that you had.

### Positions

Each position coordinate is a fraction of the space left after subtracting the size of the subtitle box. 0.0 is the left or top edge, 0.5 the middle and 1.0 the right or bottom edge. The box therefore stays inside at any size, and one at the bottom grows upwards. The screen and the camera have separate positions.

`overlay.position_y = "margin_top"` keeps a fixed distance from the top instead. On macOS and Wayland, that distance starts below menu bars and panels. A number refers to the whole screen, so the subtitles can cover a panel.

Use `airsub position screen` or `airsub position camera` to preview a position without opening the input devices. The editor changes only the two position values and preserves comments and all other settings. A running airsub uses the new position the next time the subtitles change. Other settings need a restart.

### Limits and tuning

| Setting | Range | Default |
| --- | --- | --- |
| `asr.threads` | 1 to 64 | 2 |
| `asr.beam` | 1 to 16 | 4 |
| `translate.timeout_ms` | 100 to 120000 | 5000 |
| `translate.max_in_flight` | 1 to 16 | 2 |
| `translate.partial_debounce_ms` | 50 to 10000 | 400 |
| `overlay.max_lines` | 1 to 10 | 2 |
| `overlay.hold_ms` | 100 to 3600000 | 6000 |
| `overlay.fade_ms` | 0 to 10000 | 400 |
| `camera.width` × `camera.height` | 160×120 to 3840×2160, even numbers | 1280×720 |
| `camera.fps` | 1 to 60 | 30 |
| `camera.text_scale` | 0.25 to 4.0 | 1.0 |

- The camera and the system decide which sizes and rates really work. Subtitles take up the same share of the picture at every resolution.
- If the CPU is too slow, set `low_cpu = true` and `beam = 1`, and limit `languages` to one. Each additional language adds to the cost of repeated recognition.
- Keep `skip_silence = true` so that the recognizer rests while nobody speaks.
- The recognizer works in steps of 0.32 seconds and logs the step length at startup. The text of an unfinished sentence can still change.
- This guide has no end-to-end latency figures. The frame rates in the platform guides measure video delivery alone.

### Other limits

- The overlay is an ordinary window. OBS shows it in a display capture, but not in a game or window capture. Use the virtual camera to get a picture that includes the subtitles.
- Audio input uses WASAPI on Windows, CoreAudio on macOS and ALSA on Linux. With PipeWire or PulseAudio, it goes through an ALSA plugin such as `pipewire-alsa`.
- Color emoji in COLRv1 format are left blank. This affects Noto Color Emoji in recent Fedora versions.

## Models

`airsub models download` is the only command that downloads models. It accepts model names or language codes and always includes the voice detection model. For example, `en` installs `en-es-it-pt` and `de` installs `fr-de`. An unknown name lists all available models. The command does not change the settings. `airsub models list` works offline.

All files come from [saeroun-ai/tinyasr](https://github.com/saeroun-ai/tinyasr/tree/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models), a public fork of tinyasr, at commit `8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0`. The commit matches tinyasr 0.1.0, which `Cargo.toml` pins as `=0.1.0`.

The catalog in `src/models.rs` lists 38 recognition models. Most downloads are about 30 to 40 MB each. It records the compressed size and Git blob ID (SHA-1) of every file. For the following files, it also has the SHA-256 of the unpacked content.

| File | Compressed bytes | Git blob ID of the `.gz` file | SHA-256 of the unpacked file |
| --- | --- | --- | --- |
| `ko.tzf` | 37771646 | `f9bdfb76ffc02fc10a2ae16b1b759f62f5679b08` | `e35c44fd5da9f41daed7a7a2f18ef5cf3c00946a828de698258a28dce367dc4b` |
| `ja.tzf` | 38764152 | `72c82e4d2acc91d8a00adabec8f50d2e7c1266e4` | `a26b9d0a81371d26fd8bb53feff6488051496d9843da86a74f5838dc560b6da8` |
| `en-es-it-pt.tzf` | 32201841 | `fa7fd4dd5521159511303a93b307cef17dfbd7b7` | `93d31b5893148bc52012611ad0075fd84d1b51eee5b32bac8fca39fa1c8afdf3` |
| `silero_vad.onnx` | 1936861 | `a7c248644718ed29544de783889463a292995045` | `f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31` |

- Downloads use HTTPS and do not follow redirects. Files are unpacked while they arrive, which keeps memory use low, and may not exceed 512 MiB unpacked.
- A file gets its final name only after its size and hashes match. A failed or cancelled download leaves no usable file behind.
- Existing files are never replaced. Running the command again installs only what is missing. If the SHA-256 is known, the existing file is checked too, and a mismatch is reported. Other existing files are not checked.

To change the tinyasr version, update the pinned crate, the commit and the catalog together. Verify every size and hash against the new commit, then run `real_models` with a real model.

## Privacy

With translation off, airsub uses the network only for `airsub models download`. Audio is recognized on the computer and never sent.

With translation on, recognized sentences go to the configured server. With OpenAI and DeepL, the text leaves the computer. By default, Ollama is contacted on the same computer. With `partials = true`, unfinished sentences are sent too.

### Keys and servers

- Keys come only from environment variables. `translate.api_key_env` holds the name of a variable, never the key. A key in the settings file is an error, and the message does not repeat it.
- `OPENAI_API_KEY` is used only for `https://api.openai.com`. `DEEPL_API_KEY` is used only for `https://api.deepl.com` and `https://api-free.deepl.com`.
- Any other `base_url` gets no key unless `api_key_env` names one. For a DeepL-compatible server, `api_key_env` is required.
- airsub refuses to send a key over plain HTTP, except to the same computer. It also rejects a `base_url` that contains credentials or a query.
- Redirects are not followed, so text cannot be passed on to a server that nobody configured.

### Logs

Recognized text, translations and keys must never appear in logs or error messages, even with `--verbose`. The logger prints only airsub's own messages, because HTTP libraries can log what they send. Logs do contain device names and file paths.

## Before you send a change

- [ ] The checks for every package you changed pass.
- [ ] A changed setting is updated in `src/config.rs`, `config.example.toml`, the documentation and the command line tests.
- [ ] Tests use temporary settings and generated input where possible.
- [ ] Logs and errors contain no recognized text, translations or keys.
- [ ] Anything you could not test on a real system is marked as untested.

airsub is licensed under [GPL-3.0-or-later](../LICENSE). [NOTICE.md](../NOTICE.md) lists the origin of third-party parts and training data.
