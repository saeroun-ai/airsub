# Working on airsub

airsub is a native application for live captions on screen and in video calls. It uses Rust 2024 and requires Rust 1.89 or later. It transcribes microphone audio locally with tinyasr. Translation and camera output are optional. Keep input latency, idle CPU use and memory consumption low. Do not add a webview.

Edit this file for shared project instructions. Keep `AGENTS.md` as a relative symlink to `CLAUDE.md`.

## Where documentation belongs

- The user guides are [Korean](README.md) (default), [Japanese](README.ja.md) and [English](README.en.md). Keep the centered icon and language links in the same order in each guide, with the current language in bold. Update all three together when a command, default or setup step changes. Keep the examples equivalent and runnable.
- Write developer documentation in English. Put build prerequisites, architecture, model verification and testing in [the development guide](docs/development.md). Keep platform setup and diagnostics in the camera guides below, and release instructions in [DISTRIBUTING.md](DISTRIBUTING.md).
- Keep CLI help and diagnostics in English. Check `src/main.rs`, `src/config.rs`, `config.example.toml` and `tests/cli.rs` together when changing options. The example file also supplies the initial user configuration.

## Changes that affect live captions

- Keep audio callbacks and window event handlers free of inference, network requests and blocking queue operations. The callback in `src/audio/` sends mono `f32` blocks at the device rate. The worker in `src/asr/` resamples them to 16 kHz for tinyasr. Keep queues bounded and preserve worker shutdown and error propagation.
- `src/pipeline.rs` posts the source text immediately. In `src/events.rs` and `src/subtitle.rs`, match both `id` and `rev` of a `SegmentKey` before accepting a translation. A failed or stale request must never remove or replace newer source text.
- Translation is off by default. Add providers through `Translator` and `translate::build` and validate their settings in `src/config.rs`. Test request handling and cancellation in `tests/translation.rs`. Keep API keys in environment variables. Never forward a service's default key to a custom endpoint or log credentials, transcripts or translations.
- Preserve click-through behavior and focus. Redraw only on state changes or scheduled visibility updates. Check X11 transparency before updating the pinned softbuffer version.
- Keep screen and camera positions independent. When saving from `src/editor/`, preserve unrelated TOML settings and comments in `src/position.rs`.
- `src/paths.rs` owns the layout under `~/.airsub` or `%USERPROFILE%\.airsub`. Preserve legacy file lookup. Only download models on explicit request. When updating tinyasr, verify the pinned `saeroun-ai/tinyasr` revision, sizes and hashes in `src/models.rs`.

## Camera boundaries

`--output` selects screen, camera or both. `--camera-device` selects the input and `--camera-output` selects the virtual device or backend. Prepare the output before opening the webcam. Reject feedback from AirSub Camera. Deliver the latest frame without waiting for ASR or translation.

- [Linux](docs/camera-linux.md) — `auto` selects the v4l2loopback device named `AirSub Camera`. Keep `pipewire` and `v4l2+pipewire` explicit. Compose each frame once for dual output.
- [Windows](docs/camera-windows.md) — Keep the app in `src/camera/windows/` and the DLL in `native/windows/` compatible across processes. Check IPC permissions and frame layout on both sides. Resolve Windows 11 Media Foundation virtual camera APIs dynamically to preserve Windows 10 DirectShow support.
- [macOS](docs/camera-macos.md) — Keep the app and the CoreMediaIO extension in `native/macos/` in sync. Verify signing, activation and video delivery on a Mac.

## Verification and release

Run the relevant checks from the repository root. The root app and the two native components are independent Cargo packages. Track all three lockfiles.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
cargo test --locked --manifest-path native/windows/Cargo.toml --target-dir target
cargo test --locked --manifest-path native/macos/Cargo.toml --target-dir target
python3 -B -m unittest discover -s native/macos
```

Use a temporary home and synthetic inputs for automated tests. If using Wine, isolate `HOME`, `XDG_DATA_HOME` and `WINEPREFIX` and disable desktop integration. A separate prefix alone can still change host file associations.

For camera changes, check enumeration, changing frames and shutdown in a receiving app. Report native runs, cross-compilation, synthetic input and physical hardware tests separately.

The project uses GPL-3.0-or-later. Keep release inputs in the allowlist in `scripts/package-release.py`. Verify the corresponding source archive builds offline, includes the required notices and excludes models, credentials and personal settings.
