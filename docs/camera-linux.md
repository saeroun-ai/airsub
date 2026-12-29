# Linux virtual camera

airsub draws subtitles on the camera picture and sends the result to a virtual camera called "AirSub Camera". By default it uses the v4l2loopback kernel module, which you set up once. The virtual camera is then meant to appear in the camera lists of browsers, meeting apps and OBS like any other camera. Browser settings are not changed.

The other platforms are covered in [Windows virtual camera](camera-windows.md) and [macOS virtual camera](camera-macos.md).

```text
V4L2 camera ───────▶ latest frame ─▶ draw subtitles ─┬─▶ v4l2loopback "AirSub Camera"  (default)
(or test picture)                                    └─▶ PipeWire "AirSub Camera"      (only if requested)
```

With `v4l2+pipewire`, each composed frame goes to both outputs.

## What has been tested

The current results come from a Fedora 45 virtual machine (kernel 7.3.11) with v4l2loopback 0.15.4 (`exclusive_caps=1`) and the virtual input device vivid. No physical webcam was used.

- V4L2 output was tested with Chrome. `auto` found "AirSub Camera" even with other v4l2loopback devices present. Headless Chrome 158, with its camera settings unchanged, listed the camera and received 55 frames at 640×480 in 1.8 seconds. A second airsub process that tried to write to the same device was refused.
- PipeWire output was tested with Fedora's camera app, GNOME Camera (Snapshot) 51.0. Selecting "AirSub Camera" showed moving video with subtitles. In this environment, where WirePlumber was already running, sending with `auto` made only the source camera appear in the app, and airsub was already using that camera.
- Simultaneous output was tested in an isolated KVM virtual machine. One vivid input was sent with `--camera-output v4l2+pipewire` while both apps were in use. Chrome 158, with its camera settings unchanged, received 55 frames at 640×480, and the GNOME Camera 51.0 preview showed the video with subtitles.

The following have not been tested.

- Input from a physical webcam
- V4L2 output to OBS
- Other browsers and meeting apps

Earlier results date from when PipeWire was the default output. It was tested with a test picture in an isolated Fedora 45 environment. With PipeWire 1.6.12 and the camera input plugin of OBS 32.2.2, 640×480 YUY2 video at 30 fps appeared with subtitles. GStreamer received 185 frames of 1920×1080 video at 60 fps in each of BGRx and YUY2. These figures describe video delivery only. Speech recognition and translation latency must be measured separately.

## Choose an output

| `camera.output` | Destination | Requirements |
| --- | --- | --- |
| `"auto"`, `"v4l2"` | The v4l2loopback device named exactly "AirSub Camera", whatever its number | The v4l2loopback kernel module |
| A device path such as `"/dev/video10"` | The v4l2loopback device with that number. Other programs see it under that device's own name. | The v4l2loopback kernel module |
| `"pipewire"` | Programs that read PipeWire cameras | A running PipeWire. No kernel module is needed. |
| `"v4l2+pipewire"` | Both `"v4l2"` and `"pipewire"` | Both of the above |

If `auto` cannot use the device, airsub reports the reason and how to fix it, then exits before turning on the physical camera. It never switches to PipeWire or adds it on its own.

Choose the output that suits the receiving app.

| Receiving app | `camera.output` |
| --- | --- |
| One app that reads V4L2 cameras, such as Chrome | `"auto"` |
| One app that reads PipeWire cameras, such as Fedora's camera app (GNOME Camera) | `"pipewire"` |
| One app of each kind at the same time | `"v4l2+pipewire"` |

**Use each V4L2 device in only one app at a time.** When two programs read the same v4l2loopback 0.15.4 device with MMAP, the second failed with `EBUSY` at `VIDIOC_REQBUFS`. `v4l2+pipewire` gives a V4L2 app and a PipeWire app separate paths. It does not let two V4L2 apps share the camera.

**Select "AirSub Camera" in the app, not the source camera.** airsub is using the source camera, so other apps report it as busy.

## Set up v4l2loopback

airsub does not install or load the module. Complete these steps yourself once.

### 1. Install the module

| Distribution | Command |
| --- | --- |
| Fedora | Enable the free repository of [RPM Fusion](https://rpmfusion.org/Configuration), then run `sudo dnf install akmod-v4l2loopback "kernel-devel-$(uname -r)"` |
| Ubuntu, Debian | `sudo apt install v4l2loopback-dkms "linux-headers-$(uname -r)"` |
| Arch | `sudo pacman -S v4l2loopback-dkms linux-headers`. If you use another kernel, install the headers package for that kernel. |

The module is built for the running kernel. If Fedora cannot find a matching `kernel-devel`, update the system, restart, and then install. The build can continue for several minutes after the installation finishes. You can also run it immediately with `sudo akmods`.

#### Secure Boot

With Secure Boot enabled, only signed modules can be loaded. This is the cause if `modprobe` fails with `Key was rejected by service`.

- On Fedora, create a key with `sudo kmodgenca -a` and request its enrollment with `sudo mokutil --import /etc/pki/akmods/certs/public_key.der`. Restart, select **Enroll MOK** on the blue screen, and enter the password you chose earlier. If the module was built before the key existed, rebuild it with `sudo akmods --force`.
- On Ubuntu and Debian, if the installation asks you to set a password, enroll the key in the same way at the next restart.

### 2. Load the module

First check whether the module is already loaded. If this prints anything, go to [If the module is already in use](#if-the-module-is-already-in-use).

```sh
lsmod | grep v4l2loopback
```

If it prints nothing, load the module.

```sh
sudo modprobe v4l2loopback exclusive_caps=1 card_label="AirSub Camera"
```

The device gets a free number. airsub finds it by name, so you do not need to choose one.

**Do not leave out `exclusive_caps=1`.** Without it, the device reports itself as both a camera and an output device, and Chromium-based browsers leave such devices out of their lists. airsub warns you if the device still reports both after it starts sending video.

Check the name. One line must be `AirSub Camera`.

```sh
cat /sys/class/video4linux/*/name
```

### 3. Load the module at every boot

A module loaded with `modprobe` is gone after a restart. To load it every time, create the two files below. First check for existing settings. If there are any, edit them instead of creating new files.

```sh
modprobe --showconfig | grep v4l2loopback
```

`/etc/modules-load.d/v4l2loopback.conf`

```text
v4l2loopback
```

`/etc/modprobe.d/v4l2loopback.conf`

```text
options v4l2loopback exclusive_caps=1 card_label="AirSub Camera"
```

### If the module is already in use

If something else, such as the OBS virtual camera, has already loaded v4l2loopback, running `modprobe` again ignores the options and creates no new device. Leave the existing device alone and use one of the following methods.

#### Create two devices from the next boot

List both devices in `/etc/modprobe.d/v4l2loopback.conf` and restart. Create the `/etc/modules-load.d` file as described above too. If the existing device has its own name and options, keep them in the first position.

```text
options v4l2loopback devices=2 exclusive_caps=1,1 card_label="OBS Virtual Camera,AirSub Camera"
```

#### Add a device now

Recent versions of `v4l2loopback-ctl` can add a device while the module is loaded. Your distribution's version may not support this, so first check that `v4l2loopback-ctl --help` lists `add` and uses the same option names. The device is gone after a restart.

```sh
sudo v4l2loopback-ctl add -n "AirSub Camera" -x 1
```

### Unload the module

Close every program that uses the devices, then run this command. It removes all v4l2loopback devices, including the one for OBS.

```sh
sudo modprobe -r v4l2loopback
```

To stop the module from loading at boot, also delete the two files you created above.

## Get started

To use a physical camera, you must be able to open `/dev/videoN`. A logged-in desktop user usually can. If you get a permission error, check that your user is in the `video` group.

Start with the test picture, which needs no camera.

```toml
[output]
camera = true

[camera]
device = "test"
```

**Start airsub first**, then select "AirSub Camera" in your browser, meeting app or OBS. A white line moves over color bars. A device with `exclusive_caps=1` appears as a camera only while airsub is sending video. If the app was already open, reload the page or restart the app. In OBS, use the "Video Capture Device (V4L2)" source.

Once that works, switch to a physical camera.

```sh
airsub --list-cameras
```

```text
usb-046d_HD_Pro_Webcam_C920-video-index0  HD Pro Webcam C920 (/dev/video0)
```

Set `camera.device` to the ID at the start of the line.

| `camera.device` | Meaning |
| --- | --- |
| `"default"` | The first physical camera that sends color video. Virtual and infrared cameras are not chosen. |
| An ID from the list | That camera. This is usually the most reliable choice. The ID normally comes from `/dev/v4l/by-id` and stays the same when the camera is reconnected. If the camera has no link there, airsub uses its `/dev/v4l/by-path` name, which depends on the port it is plugged into. If it has neither, the ID is the `/dev/videoN` path, whose number can change. |
| A camera name | The camera with that name. If several share the name, airsub reports an error instead of choosing one. |
| `"/dev/video0"` | The device with that number. Numbers can change with the order in which cameras are connected. |
| `"test"` | The test picture. No camera is opened. |

If the specified camera is missing, airsub reports an error and does not use another one. Devices named "AirSub Camera" are not listed and cannot be selected as input. The output device cannot be used as input either.

## Output device safeguards

- airsub writes only to devices whose driver is v4l2loopback. If you give it the path of a physical camera or a regular file, it exits without writing anything.
- `auto` does not use v4l2loopback devices with other names. If only a device for OBS exists, airsub reports an error.
- If several devices are named "AirSub Camera", airsub does not choose one. Set `camera.output` to a specific `/dev/videoN`.
- airsub does not use a device that another program is already sending video to.

## PipeWire output

Use PipeWire when you cannot install the kernel module. The camera appears only in programs that read PipeWire cameras, and browsers may need a settings change.

```toml
[camera]
output = "pipewire"
```

To change the output for a single run, use `airsub --output camera --camera-output pipewire`.

### Use V4L2 and PipeWire together

Use `v4l2+pipewire` to run one app of each kind at the same time, such as Chrome and Fedora's camera app. You must also [set up v4l2loopback](#set-up-v4l2loopback).

```sh
airsub --output camera --camera-output v4l2+pipewire
```

airsub opens both outputs before it turns on the physical camera. If either cannot be opened, it exits without turning on the camera. If either is disconnected while running, it exits with an error.

If a PipeWire app lists "AirSub Camera" twice, one of the entries may be the v4l2loopback device. Selecting that one conflicts with the V4L2 app, so select the other.

### PipeWire library

airsub loads `libpipewire-0.3.so.0` when PipeWire camera output starts. Fedora and Ubuntu desktops usually have it already. If it is missing, install `pipewire-libs` on Fedora or `libpipewire-0.3-0t64` on recent Ubuntu versions (`libpipewire-0.3-0` on older ones). The library is not needed for building or for other outputs.

### Receive PipeWire video in OBS

Add a PipeWire video capture source and select "AirSub Camera". The source has a name such as "Video Capture Device (PipeWire)". Depending on the OBS version, it may be marked as beta or be unavailable.

If the device is listed but shows no video, open **Video Format** and select YUY2 at the resolution set in airsub. In the test environment, the video connection failed when no format was selected.

### Receive PipeWire video in a browser

The browser must be set to use PipeWire cameras. Setting names and defaults vary by version.

- In Firefox, use `media.webrtc.camera.allow-pipewire` in `about:config`.
- In Chrome and Chromium-based browsers, use `enable-webrtc-pipewire-camera` in `chrome://flags`.

Browsers connect through the camera portal (`xdg-desktop-portal`), so WirePlumber and the portal must be running. A permission prompt may appear the first time.

## Video formats

- For input, airsub reads YUYV, NV12, I420 (YU12) and MJPEG. It matches the configured size first and then the frame rate. If it has a choice, it avoids modes that are both below 24 fps and more than 5% below the configured rate. With `fps = 10`, for example, a 10 fps mode is not avoided. If modes are otherwise equal, it prefers an uncompressed format.
- If the input size differs from the configured size, the picture is scaled with its aspect ratio preserved, and the remaining area is black.
- v4l2loopback output is YUYV at the configured size.
- PipeWire output offers BGRx and YUY2 at the configured size and frame rate, and the receiving program chooses one. With BGRx, airsub composes directly in PipeWire's buffer.

## Latency and load

- Frames are not queued. Each new frame is composed and sent immediately. If airsub falls behind, it drops old frames and uses only the latest one.
- Output runs at the configured frame rate but follows the camera's timing. If the camera is slower, which is common in low light, airsub sends the last frame again with the latest subtitles.
- v4l2loopback receives frames even when no program is watching, because this is what makes the camera appear in browser lists. The picture is black until the physical camera is ready.
- With PipeWire, frames are converted and composed only while a program is watching.
- With `v4l2+pipewire`, the camera is still opened only once and each frame is composed only once. The composed frame is copied to PipeWire only while a program is watching there.
- With every output, the physical camera and its indicator light stay on while airsub is running.
- Decoding MJPEG uses CPU time. If the load is too high, reduce the size or frame rate.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| `v4l2loopback is not loaded` | Run the `modprobe` command in [Load the module](#2-load-the-module). If the error returns after each restart, follow [Load the module at every boot](#3-load-the-module-at-every-boot). |
| `none of its devices is called "AirSub Camera"` | The module was loaded for something else. See [If the module is already in use](#if-the-module-is-already-in-use). |
| `several devices are called "AirSub Camera"` | Set `camera.output` to one of the paths in the error message. |
| `another program is already sending pictures to it` | Check whether another airsub process or the OBS virtual camera is writing to the device. If not, check whether the device's `keep_format` setting is on. |
| `no permission to write to it` | Check that your user is in the `video` group. Log in again after changing groups. |
| `it is fixed to 1920x1080 ...` | A program that was watching the device has kept the previous size in place. Close it, or set `camera.width` and `camera.height` to match. |
| "AirSub Camera" is missing from the browser's list | Check that airsub is running and has not warned about `exclusive_caps`. If both are fine, reload the page or restart the browser. |
| `another program is using the camera` | Only one program can use a V4L2 camera. Check whether another meeting app or OBS is using the physical camera. |
| The camera works in one V4L2 app but is busy in another | Check whether both apps are reading the same v4l2loopback device, and close one. If one of them is a PipeWire app, use `v4l2+pipewire`. |
| Fedora's camera app shows only the source camera, which is busy | Run airsub with `--camera-output pipewire` or `v4l2+pipewire` and select "AirSub Camera". |
| `cannot connect to PipeWire` | Check that PipeWire is running with `systemctl --user status pipewire`. |
| The camera is missing from the list with PipeWire output | Check that the app supports PipeWire cameras. If the camera appears in the Video section of `wpctl status`, airsub is working correctly. |
| A laptop's built-in camera is missing from the list | It may be a MIPI camera. See [Limitations](#limitations). |
| The picture turns black | The camera was disconnected or sent no video for 5 seconds. Video resumes automatically when the same camera returns. |

Run `airsub --verbose` for more detail about the selected format and connection status.

## Limitations

- Cameras that work only through libcamera or PipeWire, such as the MIPI cameras in recent laptops (Intel IPU6 and others), cannot be used as input. Multiplanar V4L2 devices are not supported either.
- PipeWire cannot connect a receiving program that insists on a size or frame rate other than the configured one. The most widely compatible setting is 1280x720 at 30 fps.
- With `pipewire` and `v4l2+pipewire`, airsub exits with an error if PipeWire restarts, and you must start airsub again.
- airsub does not handle audio for the virtual camera. Select your microphone in the meeting app as usual.

## Development

Build instructions are in [Development](development.md).

| Path | Contents |
| --- | --- |
| `src/camera/linux.rs` | Overall flow, pacing, disconnection and reconnection |
| `src/camera/linux/devices.rs` | Finding and selecting cameras |
| `src/camera/linux/capture.rs` | Format selection and reading directly from driver memory |
| `src/camera/linux/v4l2.rs` | Kernel interface |
| `src/camera/linux/convert.rs` | Color conversion, MJPEG and scaling |
| `src/camera/linux/loopback.rs` | Finding v4l2loopback devices and writing to them |
| `src/camera/linux/pipewire.rs`, `pod.rs` | PipeWire output |

`cargo test camera::linux` does not use a camera, v4l2loopback or PipeWire. Real outputs are tested separately. The test below sends the test picture for 12 seconds, so connect a receiving program during that time. With `pipewire`, the test fails if no program is receiving.

```sh
AIRSUB_TEST_CAMERA_OUTPUT=v4l2 cargo test live_output -- --ignored --nocapture

# You can also set the size and frame rate. The output can be pipewire, v4l2+pipewire or /dev/videoN too.
AIRSUB_TEST_CAMERA_OUTPUT=pipewire AIRSUB_TEST_CAMERA_WIDTH=1920 AIRSUB_TEST_CAMERA_HEIGHT=1080 \
  AIRSUB_TEST_CAMERA_FPS=60 cargo test --release live_output -- --ignored --nocapture
```
