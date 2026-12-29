<h1 align="center">
  <img src="assets/airsub.svg" width="112" height="112" alt=""><br>
  airsub
</h1>

<p align="center">
  <a href="README.md">한국어</a> · <a href="README.ja.md">日本語</a> · <strong>English</strong>
</p>

airsub turns speech from your microphone into live subtitles. Display them on your screen or add them to your webcam video for OBS and video calls. Speech recognition runs on your computer. Translation is optional.

## Install and preview subtitles

Download and extract the archive for your system from the [releases page](https://github.com/saeroun-ai/airsub/releases). If there’s no matching archive, follow the [build instructions](docs/development.md#build-from-source).

Open a terminal in the extracted folder and try the demo. It shows sample subtitles without a microphone, camera or speech model. Press `Ctrl+C` in the terminal to quit.

| System | Run the demo | Use this in place of `airsub` below |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

## Caption your voice

Download the model for the language you speak. You only need to do this once. The default language is Korean. **For English**, run `airsub models download en` and use the English row below to update your settings.

| Spoken language | Download | `model` | `languages` |
| --- | --- | --- | --- |
| Korean | `airsub models download ko` | `"ko.tzf"` | `["ko"]` |
| Japanese | `airsub models download ja` | `"ja.tzf"` | `["ja"]` |
| English | `airsub models download en` | `"en-es-it-pt.tzf"` | `["en"]` |

Downloading a model leaves the active language unchanged. To use a language other than Korean, edit the two values under `[asr]` in the settings file airsub creates on first use. The English model also supports Spanish (`es`), Italian (`it`) and Portuguese (`pt`).

- On Linux and macOS, open `~/.airsub/config.toml`.
- On Windows, open `%USERPROFILE%\.airsub\config.toml`.

Here’s an example for English. Edit the existing values. Adding a duplicate section causes an error.

```toml
[asr]
model = "en-es-it-pt.tzf"
languages = ["en"]
```

Save the file and run `airsub` in the terminal. As you speak, subtitles appear near the top of your screen. You can click straight through them to the window underneath. Restart airsub after changing settings.

## Common tasks

| Task | Command |
| --- | --- |
| Show subtitles on screen only (default) | `airsub --output screen` |
| Send video to the virtual camera only | `airsub --output camera` |
| Use both outputs | `airsub --output both` |
| List microphones and choose one | `airsub --list-devices` → `airsub --audio-device "name"` |
| List webcams and choose one | `airsub --list-cameras` → `airsub --output camera --camera-device "name"` |
| Use the second monitor | `airsub --monitor 1` |
| Position on-screen subtitles | `airsub position screen` |
| Position webcam subtitles | `airsub position camera` |

Screen and camera positions are saved separately. In the preview, drag the subtitles or use the arrow keys. Press `Enter` to save or `Esc` to cancel. If airsub is running, the new position takes effect with the next subtitle.

Use `[style]` to change font sizes and colors. To resize only the camera subtitles, adjust `text_scale` under `[camera]`. See [config.example.toml](config.example.toml) for all settings, with comments in Korean.

## Use subtitles in OBS and video calls

Skip this section if you only want on-screen subtitles. To send captioned video to another app, set up the virtual camera first.

| System | Initial setup |
| --- | --- |
| [Windows 10 and 11](docs/camera-windows.md#install-and-uninstall) | Open PowerShell as an administrator. In the extracted `camera` folder, run `powershell -ExecutionPolicy Bypass -File .\install.ps1` once. Run airsub as a regular user after setup. |
| [Linux with Chrome or another V4L2 app](docs/camera-linux.md#set-up-v4l2loopback) | Install v4l2loopback and create a device named `AirSub Camera` with `exclusive_caps=1`. |
| [Linux with Fedora Camera or another PipeWire app](docs/camera-linux.md#pipewire-output) | No extra module is needed. Append `--camera-output pipewire` to the launch command below. |
| [macOS](docs/camera-macos.md#install-and-activate) | Install a separately signed camera extension and enable it in System Settings. Release archives omit the extension. It has yet to be verified on a Mac. |

1. Start `airsub --output camera` first. To test without a webcam, use `airsub --demo --output camera`.
2. Select **AirSub Camera** in OBS or your meeting app. airsub uses the physical webcam.

To use Chrome and Fedora Camera at the same time on Linux, set up v4l2loopback as described above, then run `airsub --output camera --camera-output v4l2+pipewire`.

## Translation and privacy

Translation is off by default. The original text appears immediately, followed by the translation underneath. To translate speech into Japanese on your computer, download `gemma3:4b` in Ollama and edit `[translate]` in your settings file.

```toml
[translate]
provider = "ollama"
model = "gemma3:4b"
target = "ja"
```

| `provider` | What it needs | Where recognized sentences go |
| --- | --- | --- |
| `ollama` | `model` | Ollama on your computer (default address) |
| `deepl` | Environment variable `DEEPL_API_KEY` | DeepL |
| `openai` | `model` and environment variable `OPENAI_API_KEY` | OpenAI |

Set `target` to the language you want to read. Set `provider = "none"` to turn translation off. Keep API keys out of the settings file. For DeepL, set the environment variable in the terminal where you start airsub.

- Linux, macOS — `export DEEPL_API_KEY="your-key"`
- Windows PowerShell — `$env:DEEPL_API_KEY = "your-key"`

airsub keeps microphone audio on your computer. With translation off, airsub uses the network only to download models. If you turn on DeepL or OpenAI, the recognized sentences are sent to that service.

## Troubleshooting

| Problem | What to check |
| --- | --- |
| Another app says the camera is in use | airsub is using the physical camera. Select **AirSub Camera** in that app instead. |
| airsub cannot open the camera | Close other apps that are using the physical camera, and check that your system settings allow camera access. |
| AirSub Camera is not in the list | Make sure the one-time setup is done. Start airsub first, then restart the app or reload the page. |
| No subtitles when you speak | Check the model and microphone with `airsub models list` and `airsub --list-devices`. On macOS, your terminal app needs microphone permission. |
| No subtitles over a game | They cannot appear over exclusive full screen on Windows. Switch the game to borderless window mode. |
| Subtitles missing from OBS window or game capture | The on-screen subtitles are a separate window. Use display capture or AirSub Camera. |
| Missing Korean or Japanese characters on Linux | Install Noto Sans CJK fonts. |
| Background is not transparent on Linux X11 | Turn on a compositor such as picom. |
| High CPU use | Under `[asr]`, set `low_cpu = true` and `beam = 1`, and limit `languages` to one language. |

Settings and models from older versions still work. The [development guide](docs/development.md#older-locations) explains how to move them to the new location.

## Special Thanks

Thanks to [Dmytro Karaush](https://github.com/dkaraush) and the [tinyasr](https://github.com/dkaraush/tinyasr) contributors for sharing their speech recognition engine and models. They let airsub transcribe speech in real time on your computer.

Thanks also to the Silero Team for [Silero VAD](https://github.com/snakers4/silero-vad), which helps airsub detect when someone is speaking.

## License

airsub is licensed under [GPL-3.0-or-later](LICENSE) and comes with no warranty. You may use it for monetized streams. See [NOTICE.md](NOTICE.md) (in Korean) for the origin of the models and third-party components, and the [distribution guide](DISTRIBUTING.md) if you want to redistribute it.
