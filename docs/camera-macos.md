# macOS virtual camera

On macOS, airsub needs a **camera extension** (a CoreMediaIO Camera Extension) to appear as a camera in other apps. The extension is inside `AirSub Camera.app` and works only after you turn it on yourself. OBS and ffmpeg are not required.

> **Verification status.** So far this feature has only passed type checking for `aarch64-apple-darwin` and unit tests, both on Linux. Do not distribute it until linking, signing, activation and video delivery have been verified on a real Mac. The remaining checks are listed under [To verify on a real Mac](#to-verify-on-a-real-mac).

## Requirements

- macOS 12.3 or later
- A signed `AirSub Camera.app`

macOS does not activate an unsigned extension. To build the app yourself, you need a paid Apple Developer Program account. You do not need this app if you only use the screen overlay.

## Install and activate

1. Move `AirSub Camera.app` to the `/Applications` folder. It cannot be activated from any other location.
2. Open the app and click **Activate**, or run this in a terminal.

   ```sh
   "/Applications/AirSub Camera.app/Contents/MacOS/airsub-camera" activate
   ```

3. Approve the extension in System Settings.
   - On macOS 15 and later, go to **General > Login Items & Extensions > Camera Extensions**.
   - On earlier versions, go to **Privacy & Security** and click **Allow** next to the message that "AirSub Camera" was blocked.
4. Restart OBS and any video meeting apps that were already open.

To see the current state, run `airsub-camera status` with the same full path as above. The app turns the extension on or off only when you tell it to.

## Use the camera

```sh
airsub --demo --output camera    # Try it with a test picture, without a real camera
airsub --list-cameras            # Show camera IDs and names
airsub --output camera           # Send the camera picture with subtitles
```

Select **AirSub Camera** as the video capture device in OBS or as the camera in your meeting app.

- **Permission.** macOS asks for camera permission the first time you run airsub with camera output. If you started airsub from a terminal, grant the permission to the terminal app. macOS treats virtual cameras as cameras too, so the permission is required even for the test picture. If you denied it, change it in **System Settings > Privacy & Security > Camera** and restart airsub.
- **Camera selection.** `default` is the system's default camera. If that is a virtual camera, airsub uses the first physical camera instead. If a camera given by name or ID is not found, airsub reports an error and does not switch to another one. AirSub Camera itself cannot be used as the input.
- **Size.** If the aspect ratios differ, airsub adds black bars and does not crop the picture. Other apps can choose 1280×720, 1920×1080, 960×540, 640×480 or 640×360. If the chosen size differs from the one in `[camera]`, the extension scales the picture. Settings larger than 1920×1080 are scaled down, and portrait pictures get bars on the left and right.
- **When airsub is not running.** The camera stays in the camera list and shows a plain dark picture. It does not freeze on the last frame.

## Deactivate and uninstall

Deactivate the extension before you delete the app. Click **Deactivate** in the app or run this command.

```sh
"/Applications/AirSub Camera.app/Contents/MacOS/airsub-camera" deactivate
```

If you are told that a restart is required, restart the Mac and then delete the app.

## Build and sign the app

This section covers `AirSub Camera.app`. To build airsub itself, see the [development guide](development.md).

You need a Mac, Rust, Python 3.11 or later and the Xcode command line tools. If notarization tools such as `stapler` cannot be found, install Xcode.

### Prepare your Apple Developer account

1. Register an **App ID** and enable the **System Extension** capability. The default is `io.github.saeroun-ai.airsub.camera`. You cannot use an identifier that another team has already registered. If necessary, choose your own and pass it with `--bundle-id`. The extension's ID is the App ID followed by `.extension`.
2. Get a certificate. Use **Developer ID Application** for distribution, or **Apple Development** to test only on registered Macs.
3. Create a **provisioning profile** for this App ID and certificate, then download it.

### Build and sign

```sh
security find-identity -v -p codesigning    # Find the certificate name

python3 native/macos/build_app.py \
  --team ABCDE12345 \
  --identity "Developer ID Application: Your Name (ABCDE12345)" \
  --profile ~/Downloads/AirSub_Camera.provisionprofile
```

The result is `target/macos-camera/AirSub Camera.app`. If an app from an earlier build is already there, the script stops instead of overwriting it, so move that app elsewhere before you build again. The script first checks that the profile matches the team and App ID and allows the System Extension capability. It signs the extension and then the app, but it does not install, activate or notarize anything.

| Option | Purpose |
| --- | --- |
| `--unsigned` | Only checks that everything builds, without signing. macOS does not activate the extension in this app. |
| `--target` | Selects the Rust target. To support both Apple Silicon and Intel, pass the option twice, with `aarch64-apple-darwin` and `x86_64-apple-darwin`. |
| `--build 2` | Sets the build number. When you reinstall the same version, increase this number or the extension is not replaced. |

### Notarize

An app signed with a Developer ID must be notarized before distribution. In this example, `airsub-notary` is the name of a keychain profile saved with `xcrun notarytool store-credentials`.

```sh
cd target/macos-camera
ditto -c -k --keepParent "AirSub Camera.app" AirSub-Camera.zip
xcrun notarytool submit AirSub-Camera.zip --keychain-profile airsub-notary --wait
xcrun stapler staple "AirSub Camera.app"
```

After the `staple` step, compress the app again and distribute that archive. The app is also licensed under GPL-3.0-or-later, so you must provide the third-party notices and the source, including the dependencies in `native/macos/Cargo.lock`. Follow the [distribution guide](../DISTRIBUTING.md).

### Sign the airsub executable

`airsub` itself does not need the System Extension entitlement or a provisioning profile. If you sign it with the hardened runtime for notarization, you must include the microphone and camera entitlements.

```sh
codesign --force --timestamp --options runtime \
  --entitlements native/macos/airsub.entitlements \
  --sign "Developer ID Application: Your Name (ABCDE12345)" target/release/airsub
```

If you package airsub as a separate `.app`, its `Info.plist` also needs `NSCameraUsageDescription` and `NSMicrophoneUsageDescription`. Without them, macOS terminates the app.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| `is not installed or not enabled` | Run `airsub-camera status` and check that you approved the extension in System Settings. |
| `move "AirSub Camera.app" to /Applications` | Move the app to `/Applications` and run it from there. |
| The app quits as soon as it opens | This happens when the profile does not match the signature. Check the App ID, team and certificate. |
| `the signature is not valid` | If you signed with a Developer ID, check that the app is notarized. |
| `does not take pictures` | Check whether another airsub is running and whether the camera permission is granted. |
| The camera does not appear in another app | Restart that app. |
| A new version does not take effect | Rebuild with a higher `--build` number and click **Activate**. |

Use these commands to see the state of the extension and its log.

```sh
systemextensionsctl list
log show --last 10m --predicate 'process == "airsub-camera-extension"'
```

## Architecture

```text
Real camera ─ AVFoundation ─▶ airsub (adds subtitles) ─ CMIO queue ─▶ sink ─ extension ─ source ─▶ OBS, video meetings
```

- airsub puts finished frames into the extension's sink stream, and the extension passes them to its source stream. Frames are transferred as IOSurfaces, so the extension does not copy pixels when the sizes match.
- At most one frame waits in the queue. If the extension falls behind, airsub skips new frames before drawing them.
- While no app is using AirSub Camera, the extension accepts at most 10 frames per second and airsub composites no more than that. If airsub is not running either, the extension does no work.
- The extension runs in a sandbox and has no camera, network or file permissions.
- Only one program can send frames at a time, but the extension does not verify that the sender is airsub. When airsub is not running, another program with camera permission can also send frames.

| Path | Contents |
| --- | --- |
| `src/camera/macos.rs`, `src/camera/macos/` | Camera input and sending frames to the sink |
| `native/macos/src/extension/` | Camera extension |
| `native/macos/src/setup/` | App that activates and deactivates the extension |
| `native/macos/build_app.py` | Bundle, `Info.plist`, entitlements and signing |

airsub and the extension share `src/camera/macos/shared.rs` and `buffers.rs`. If you change a value that both sides must agree on, such as the camera ID, rebuild both.

## Development

You can run these checks without a Mac. They do not open a camera or install the extension.

```sh
cargo test --manifest-path native/macos/Cargo.toml --target-dir target/macos-camera
cargo clippy --manifest-path native/macos/Cargo.toml --target-dir target/macos-camera --target aarch64-apple-darwin
python3 -B -m unittest discover -s native/macos
```

### To verify on a real Mac

None of these items has been verified yet.

- [ ] `build_app.py` builds and signs the app, and the result can be notarized.
- [ ] Activate, approval, `status`, replacement with a new version and Deactivate all work.
- [ ] The picture from `airsub --demo --output camera` appears in OBS and video meeting apps.
- [ ] Sizes other than 1280×720 also work, including 1920×1080 and portrait.
- [ ] The picture, colors and frame rate are correct with a built-in camera, a USB camera and an iPhone camera.
- [ ] The camera works whether airsub starts before or after the receiving app.
- [ ] When airsub exits or is killed, the picture changes to the plain dark one. It returns when airsub starts again.
- [ ] Unplugging the camera while airsub is running produces an error. The camera still works after the Mac wakes from sleep.
- [ ] CPU usage and latency are reasonable both when no app is using the camera and when one is.
