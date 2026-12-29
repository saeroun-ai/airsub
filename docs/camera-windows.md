# Windows virtual camera

The airsub virtual camera on Windows is a single file, `airsub_camera.dll`. Install it once as an administrator, and browsers, meeting apps and OBS can select **AirSub Camera**. You do not need to change browser settings or install OBS, ffmpeg or another virtual camera.

The DLL contains two implementations. Which one is used depends on the Windows version.

| | Windows 11 | Windows 10 |
| --- | --- | --- |
| Implementation | Media Foundation virtual camera | DirectShow filter |
| `camera.output` | `auto` or `mf` | `auto` or `directshow` |
| When it appears in camera lists | Only while airsub is sending to the camera | Always, with a black picture when airsub is not running |
| Displayed name | `AirSub Camera` followed by text that Windows adds | `AirSub Camera` |

For other platforms, see [Linux](camera-linux.md) and [macOS](camera-macos.md).

## What has been tested

The DLL was installed with `install.ps1` on x64 Windows 11 (build 26100) and Windows 10 (build 19045). A test program received the 640×480, 30 fps test video sent by `airsub --demo --output camera`.

- With Media Foundation on Windows 11, the camera list (`MFEnumDeviceSources`) contained one device whose name starts with `AirSub Camera`. The test program received 45 NV12 frames in 1,471 ms, and the content changed in all 45. DirectShow also showed only that one device and delivered moving YUY2 video. When airsub quit, the device disappeared from both lists.
- With DirectShow on Windows 10, the camera list contained one `AirSub Camera`. The test program received moving 640×480 video in each of NV12, YUY2 and RGB32. The device stayed in the list after airsub quit.
- Edge 159 was tested through `getUserMedia` on a web page, using a temporary profile with only the camera permission granted in advance. It received 59 frames in 2.1 seconds from the Media Foundation device on Windows 11, and 64 frames from the DirectShow filter on each of Windows 10 and 11. In all three cases the 640×480 video kept changing.
- Installation without `-Dll` was tested on both PCs with PowerShell 5.1. It passed both when run from the folder that contains the DLL and when run from another folder. Adding the filter with `-DirectShow` was also tested on Windows 11. After `uninstall.ps1`, the registration and the DLL were gone from both PCs.

Physical webcam input, Chrome and Firefox for Windows, OBS and meeting apps have not been tested. They remain in the [checklist](#checks-on-real-windows-machines).

## Requirements

- You need x64 Windows 10 or 11. The Media Foundation implementation requires Windows 11 (build 22000 or later). Windows on ARM has not been tested.
- Administrator rights are needed only to install and uninstall. Run airsub as a regular user.
- On Windows N editions, install the **Media Feature Pack** from the optional features in Windows Settings. It is not needed if you only use the screen overlay.

## Install and uninstall

Keep `airsub_camera.dll`, `install.ps1` and `uninstall.ps1` in the same folder. In the Windows release archive, they are in the `camera` folder. If you do not have a release archive, [build the DLL](#build-the-dll) first. Open PowerShell **as an administrator**, change to that folder and run the following command.

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

`-ExecutionPolicy Bypass` applies only to this command. If a script is not marked as downloaded from the internet, as is the case for one you built yourself, the stricter `RemoteSigned` works in place of `Bypass`. You can open the script and review it before running it. It does two things.

1. It copies the DLL to `C:\Program Files\AirSub Camera`, a location that only administrators can modify.
2. It registers the DLL with `regsvr32`. On Windows 11 it registers only the Media Foundation implementation, and on Windows 10 only the DirectShow filter. The registration applies to all users of the computer.

Use the same command to update to a new version. If you were using the DirectShow filter from an earlier version on Windows 11, the update unregisters it. This prevents a second camera with the same name and a black picture from appearing.

If the script reports that it cannot replace a file, close airsub and every program that uses a camera, then run it again. On Windows 11, the Windows camera service may hold the DLL a little longer. If it still fails, restart Windows and then install.

To uninstall, run the following command. It removes all registrations and deletes the copied files.

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```

airsub never installs or registers the camera itself and never asks for administrator rights. If you turn on camera output without installing the DLL, airsub reports an error before it opens the physical camera.

## Use the camera

```powershell
airsub --demo --output camera    # check with a test picture, without a physical camera
airsub --list-cameras            # names of the physical cameras
airsub --output camera           # send the camera picture with subtitles
```

Select **AirSub Camera** in an OBS **Video Capture Device** source, or in the camera settings of your browser or meeting app. On Windows 11, **start airsub first**, or the camera will not be in the list. If a program that was already open does not find the new camera, restart the program or reload the page.

### Camera permission

Desktop apps must be allowed to use the camera. The setting is under **Settings > Privacy & security > Camera** on Windows 11 and **Settings > Privacy > Camera** on Windows 10. On Windows 11, this may be required even if you only send the test picture.

### Output selection

Set the output with `camera.output` or `--camera-output`. The value `"AirSub Camera"` means the same as `"auto"`. If you specify `mf` or `directshow`, airsub uses only that implementation. If it is unavailable, airsub exits with an error instead of switching to the other one.

### Input selection

- `default` is the first physical camera. Virtual cameras from other programs are used only if you specify them by name.
- If the specified camera does not exist, or the name matches more than one, airsub reports an error instead of choosing another camera.
- If several cameras have the same name, `--list-cameras` shows the ID before the name.
- AirSub Camera itself cannot be selected as input.
- Input is read through Media Foundation. Older capture cards and virtual cameras that support only DirectShow do not appear in the list.

### Picture size

If the aspect ratios differ, airsub adds black bars instead of cropping. Other programs can choose the size set in `[camera]` or 1280×720, 1920×1080, 640×480 or 640×360. The DLL scales the picture if the chosen size differs. Sizes whose width is not a multiple of 4 are not offered.

### Quitting airsub and using several programs

- On Windows 11, the camera disappears from the list when airsub quits, so programs that were showing it lose their camera connection. The DirectShow filter stays in the list and switches to a black picture. Neither keeps showing the last frame.
- Several programs can view the camera at the same time. Only one airsub in each Windows session can send to the camera. A second one in the same session reports an error and exits.

### Add the DirectShow filter on Windows 11

Windows 11 also shows the Media Foundation virtual camera to DirectShow programs, so the filter is usually unnecessary. Install it only if an older program cannot find the camera.

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -DirectShow
airsub --output camera --camera-output directshow
```

The filter receives video only if you explicitly specify `directshow`. Otherwise, it is just a second AirSub Camera in the list that shows a black picture. To remove only the filter, run `install.ps1` again without `-DirectShow`.

## Build the DLL

This section covers the camera DLL. To build airsub itself, see the [development guide](development.md).

On Windows, you need Rust and the MSVC build tools (or MinGW-w64).

```powershell
powershell -ExecutionPolicy Bypass -File native\windows\build.ps1
```

The script places the DLL and the install scripts in `target\camera-windows\package`. It does not install anything.

To use the DirectShow filter in 32-bit programs, add `-With32Bit`. This requires the MSVC build tools and `rustup target add i686-pc-windows-msvc`, and also produces `airsub_camera32.dll`. When `install.ps1` installs the DirectShow filter, it installs this file too if it is in the same folder. The 32-bit build has not been tried yet.

On Linux, build as follows and copy the DLL to Windows together with the two scripts.

```sh
cargo build --release --locked --target x86_64-pc-windows-gnu \
  --manifest-path native/windows/Cargo.toml --target-dir target/camera-windows
# Result: target/camera-windows/x86_64-pc-windows-gnu/release/airsub_camera.dll
```

The DLL is not code-signed. Smart App Control or company policy may block unsigned DLLs, so signing is recommended if you distribute it. The DLL is also licensed under GPL-3.0-or-later. Follow the [distribution guide](../DISTRIBUTING.md) and provide the third-party notices and the complete source, including the dependencies in `native/windows/Cargo.lock`.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| `is not installed` | Run `install.ps1` as an administrator. If you specified `directshow` on Windows 11, add `-DirectShow`. |
| `only the DirectShow camera is installed` | Windows 11 has only the filter from an earlier version. Run `install.ps1` again to switch to the implementation that browsers can also see. |
| `needs Windows 11` | On Windows 10, set `camera.output` to `auto` or `directshow`. |
| `Windows cannot load "AirSub Camera"` | Reinstall with the new `install.ps1`. Also check whether Smart App Control or antivirus software blocked the DLL. |
| `Windows cannot start the virtual camera` | Check that airsub and the DLL are the same version, then reinstall. If it still fails, report the problem with the error code that follows the message. |
| `another airsub already provides` | Quit the other airsub. |
| `Windows does not let airsub use the camera`, `Windows does not let airsub provide` | Allow desktop apps to use the camera in Windows Settings. |
| `the camera is busy` | Close other programs that use the same camera. |
| `Media Foundation is missing` | On an N edition, install the Media Feature Pack. |
| Not in the list on Windows 11 | Check that airsub is running with `--output camera`, then restart the program that should show the camera. |
| Not in the list on Windows 10 | Restart the program. The filter is not visible to programs that are 32-bit or use only Media Foundation. |
| The camera is listed but shows only black | Check that airsub and the program run as the same Windows user. If airsub and the DLL are different versions, reinstall. If Windows 11 lists two AirSub Cameras, select the other one. |

## Architecture

```text
physical camera ─ Media Foundation ─▶ airsub (adds subtitles)
  ├─ shared memory agreed over a pipe ─▶ Windows camera service (MF source) ─▶ browsers, apps, OBS
  └─ shared memory in the same session ─▶ filter (inside the program) ─ DirectShow ─▶ display
```

Only one of the two paths is used at a time.

- To keep latency low, airsub holds only the latest camera frame and drops older ones when it falls behind. New frames are signaled with events, so receivers do not poll at fixed intervals.
- The shared memory rotates through three frames. airsub does not wait if a reader stalls or is slow. A reader detects a frame that changed during copying and discards it. Receivers do not trust the size and version recorded in the memory and check them against the actual size.
- When closing the camera, airsub waits no more than 2 seconds for a driver that does not respond. It reports an error if the camera sends no frames for the first 15 seconds, or for 5 seconds while running.
- The Media Foundation implementation outputs NV12 and YUY2. The filter also outputs RGB32. NV12 and YUY2 use BT.601 limited range. If the colors look wrong in OBS, set the color space to 601 and the range to limited in the device properties.

### Access control

- With DirectShow, the shared memory has a name that is local to the Windows session. Its permissions allow access only to programs running as the same user and to the SYSTEM account.
- With Media Foundation, the source runs in the Windows camera service (session 0, Local Service account) and not inside the viewing program. airsub creates a camera that is visible only to the current user and opens a pipe with a new name on every run. Only that user and the Windows service accounts (Local Service and SYSTEM) can connect to the pipe, and remote connections are rejected. The source accepts video only after checking that the pipe's owner and Windows session match what airsub told it, so it does not mix in video from the airsub of another signed-in user.
- Neither implementation protects against malware running as the same user or against other services running as Local Service.

### Source layout

| Location | Contents |
| --- | --- |
| `src/camera/windows.rs`, `src/camera/windows/` | Camera input, implementation selection, virtual camera start and stop, sending frames |
| `native/windows/src/mf.rs`, `native/windows/src/mf/` | Media Foundation source |
| `native/windows/src/bridge_client.rs` | Receiving airsub frames in the camera service |
| Everything else in `native/windows/src/` | DirectShow filter and registration |
| `native/windows/*.ps1` | Build, install and uninstall |

`protocol.rs`, `bridge.rs`, `system.rs`, `fit.rs` and `pacer.rs` in `src/camera/windows/` are also compiled into the DLL. If you change the contract in `protocol.rs` or `bridge.rs`, increase the version and rebuild both airsub and the DLL. Functions needed by the MF source and functions that exist only on Windows 11 are looked up at run time, so airsub and the filter can still load on Windows 10 and N editions.

## Development checks

The following commands work without Windows. The tests cover the shared memory layout, scaling, color conversion, frame pacing, and camera and output selection.

```sh
cargo test --manifest-path native/windows/Cargo.toml --target-dir target/camera-windows
cargo clippy --all-targets --manifest-path native/windows/Cargo.toml \
  --target-dir target/camera-windows --target x86_64-pc-windows-gnu
```

On Windows, the same `cargo test` also tests the path of frames written by airsub through the filter and the MF source to the receiver. It needs no camera, installation or administrator rights, and does not disturb a running airsub. Loading of the source by the Windows camera service can be checked only after installation.

### Checks on real Windows machines

- [ ] All tests of `native/windows` and airsub pass.
- [x] Install and uninstall with `install.ps1` and `uninstall.ps1` on Windows 10 and 11.
- [ ] Build with `build.ps1`, and check that updating while the DLL is in use shows instructions.
- [ ] With `airsub --demo --output camera` running on Windows 11, Chrome, Edge, Firefox, the Windows Camera app, meeting apps and OBS each show exactly one AirSub Camera, with the picture upright and in the correct colors.
- [ ] On Windows 10, `airsub.exe` and the filter load without problems, and the camera is visible in OBS and browsers.
- [ ] 1920×1080, sizes whose width is not a multiple of 4, and 60 fps also work.
- [ ] Picture orientation, colors and frame rate are correct with several USB cameras and capture cards.
- [ ] Two programs can view the camera at the same time, and closing one does not interrupt the other.
- [ ] When airsub quits or is killed, the camera disappears on Windows 11 and the filter switches to a black picture. Both recover when airsub starts again. (So far, only the disappearance from the Windows 11 list and the continued presence in the Windows 10 list after quitting have been checked.)
- [ ] When two users are signed in and each runs airsub, each sees only their own video.
- [ ] Unplugging the physical camera while airsub is running produces an error. `Ctrl+C` exits immediately and the camera light turns off.
- [ ] The camera works with OBS running as an administrator and airsub as a regular user, and the other way around.
- [ ] If needed, build the 32-bit filter and check it in a 32-bit program.
- [ ] CPU usage and latency are acceptable.
