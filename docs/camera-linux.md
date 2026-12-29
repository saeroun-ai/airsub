# Linux 가상 카메라

카메라 영상에 자막을 그려 "AirSub Camera"라는 가상 카메라로 내보냅니다. 커널 모듈 v4l2loopback을 한 번 준비하면 브라우저와 회의 앱, OBS의 카메라 목록에 일반 카메라처럼 나오도록 만들었습니다. 브라우저 설정은 바꾸지 않습니다.

> **확인한 범위** — Fedora 45(커널 7.3.11) 가상 머신에서 v4l2loopback 0.15.4(`exclusive_caps=1`)와 가상 입력 장치 vivid로 확인했습니다. 실제 웹캠은 쓰지 않았습니다.
>
> - **V4L2 출력과 Chrome.** 다른 v4l2loopback 장치가 함께 있어도 `auto`가 "AirSub Camera"를 찾았습니다. 헤드리스 Chrome 158은 카메라 설정을 바꾸지 않은 상태에서 이 카메라를 목록에 표시했고, 640×480 영상을 1.8초 동안 55장 받았습니다. 같은 장치에 보내려던 두 번째 airsub는 거절되었습니다.
> - **PipeWire 출력과 Fedora의 카메라 앱.** GNOME 카메라(Snapshot) 51.0에서 "AirSub Camera"를 고르자 움직이는 영상과 자막이 나왔습니다. WirePlumber가 먼저 실행 중이던 이 환경에서 `auto`로 보냈을 때는 airsub가 이미 쓰고 있는 원본 카메라만 보였습니다.
> - **두 곳에 함께 보내기.** 격리된 KVM 가상 머신에서 vivid 입력 하나를 `--camera-output v4l2+pipewire`로 보내고 두 앱을 동시에 썼습니다. 카메라 설정을 바꾸지 않은 Chrome 158은 640×480 영상을 55장 받았고, GNOME 카메라 51.0의 미리보기에는 자막이 입혀진 영상이 나왔습니다.
> - **아직 확인하지 않은 것.** 실제 웹캠 입력, V4L2로 OBS에 보내는 것, 다른 브라우저와 회의 앱.
>
> 이전 확인 기록: PipeWire 출력은 기본값이던 때에 Fedora 45의 격리 환경에서 시험 영상으로 확인했습니다. PipeWire 1.6.12와 OBS 32.2.2의 카메라 입력 플러그인에서 640×480, 30fps, YUY2 영상과 자막이 나왔고, GStreamer에서는 1920×1080, 60fps 영상을 BGRx와 YUY2로 각각 185장씩 받았습니다. 이 수치는 영상 수신 속도이며 음성 인식 및 번역 지연은 따로 측정해야 합니다.

```text
V4L2 카메라 ─▶ 최신 화면 한 장 ─▶ 자막 합성 ─┬─▶ v4l2loopback "AirSub Camera"   (기본값)
(또는 시험 화면)                              └─▶ PipeWire "AirSub Camera"       (직접 지정할 때)
```

`v4l2+pipewire`를 지정하면 합성한 화면 한 장을 두 곳에 모두 보냅니다.

## 어느 출력을 쓸까요

| `camera.output` | 보내는 곳 | 필요한 것 |
| --- | --- | --- |
| `"auto"`, `"v4l2"` | 이름이 정확히 "AirSub Camera"인 v4l2loopback 장치. 번호는 상관없습니다. | 커널 모듈 v4l2loopback |
| `"/dev/video10"`처럼 장치 경로 | 그 번호의 v4l2loopback 장치. 다른 프로그램에는 그 장치의 이름으로 보입니다. | 커널 모듈 v4l2loopback |
| `"pipewire"` | PipeWire 카메라를 읽는 프로그램 | 실행 중인 PipeWire. 커널 모듈은 필요 없습니다. |
| `"v4l2+pipewire"` | `"v4l2"`와 `"pipewire"` 두 곳 모두 | 위 두 가지 모두 |

`auto`에서 장치를 쓸 수 없으면 실제 카메라를 켜기 전에 이유와 해결 방법을 알리고 끝냅니다. PipeWire를 저절로 쓰거나 더하지 않습니다.

받을 앱에 맞춰 고릅니다.

| 받을 앱 | `camera.output` |
| --- | --- |
| Chrome처럼 V4L2 카메라를 읽는 앱 하나 | `"auto"` |
| Fedora의 카메라 앱(GNOME 카메라)처럼 PipeWire 카메라를 읽는 앱 하나 | `"pipewire"` |
| 두 종류를 하나씩 동시에 | `"v4l2+pipewire"` |

**V4L2 장치 하나는 앱 하나에서만 쓰세요.** v4l2loopback 0.15.4에서 두 프로그램이 같은 장치를 MMAP 방식으로 읽자, 두 번째는 `VIDIOC_REQBUFS`에서 `EBUSY`로 실패했습니다. `v4l2+pipewire`는 V4L2 앱과 PipeWire 앱의 통로를 나눌 뿐, V4L2 앱 두 개를 함께 쓰게 해 주지는 않습니다.

**앱에서는 원본 카메라가 아니라 "AirSub Camera"를 고르세요.** 원본 카메라는 airsub가 쓰고 있어 다른 앱에서는 사용 중으로 나옵니다.

## v4l2loopback 준비

airsub는 모듈을 설치하거나 불러오지 않습니다. 아래 과정을 직접 한 번 해야 합니다.

### 1. 설치

| 배포판 | 명령 |
| --- | --- |
| Fedora | [RPM Fusion](https://rpmfusion.org/Configuration)의 free 저장소를 켠 뒤 `sudo dnf install akmod-v4l2loopback "kernel-devel-$(uname -r)"` |
| Ubuntu, Debian | `sudo apt install v4l2loopback-dkms "linux-headers-$(uname -r)"` |
| Arch | `sudo pacman -S v4l2loopback-dkms linux-headers`. 다른 커널을 쓰면 그 커널의 headers 패키지를 설치합니다. |

모듈은 지금 실행 중인 커널에 맞춰 빌드됩니다. Fedora에서 맞는 `kernel-devel`을 찾지 못하면 시스템을 업데이트하고 다시 시작한 뒤 설치하세요. 빌드는 설치가 끝난 뒤에도 몇 분 걸릴 수 있으며, `sudo akmods`로 바로 실행할 수도 있습니다.

**Secure Boot.** 켜져 있으면 서명한 모듈만 불러올 수 있습니다. `modprobe`가 `Key was rejected by service`로 실패하면 이 경우입니다.

- Fedora: `sudo kmodgenca -a`로 키를 만들고 `sudo mokutil --import /etc/pki/akmods/certs/public_key.der`로 등록을 신청합니다. 다시 시작하면 나오는 파란 화면에서 **Enroll MOK**를 고르고 앞에서 정한 암호를 넣습니다. 모듈을 키보다 먼저 빌드했다면 `sudo akmods --force`로 다시 빌드합니다.
- Ubuntu, Debian: 설치 중에 암호를 정하라고 하면, 다시 시작할 때 같은 방법으로 등록합니다.

### 2. 불러오기

먼저 모듈이 이미 올라와 있는지 확인합니다. 나오는 줄이 있으면 [이미 쓰고 있을 때](#이미-쓰고-있을-때)로 가세요.

```sh
lsmod | grep v4l2loopback
```

없으면 불러옵니다.

```sh
sudo modprobe v4l2loopback exclusive_caps=1 card_label="AirSub Camera"
```

- 장치 번호는 비어 있는 것으로 정해집니다. airsub는 이름으로 찾으므로 번호를 정할 필요가 없습니다.
- **`exclusive_caps=1`을 빼지 마세요.** 없으면 장치가 자신을 카메라이면서 출력 장치라고 알리고, Chromium 계열 브라우저는 그런 장치를 목록에서 뺍니다. airsub는 영상을 보내기 시작한 뒤 장치가 이렇게 알리면 경고합니다.

이름을 확인합니다. 한 줄이 `AirSub Camera`여야 합니다.

```sh
cat /sys/class/video4linux/*/name
```

### 3. 부팅할 때마다 불러오기

`modprobe`로 불러온 모듈은 다시 시작하면 사라집니다. 계속 쓰려면 파일 두 개를 만듭니다. 만들기 전에 이미 있는 설정이 없는지 확인하고, 있으면 새로 만들지 말고 그 설정을 고치세요.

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

### 이미 쓰고 있을 때

OBS의 가상 카메라 등이 v4l2loopback을 이미 불러왔다면, 다시 `modprobe`를 해도 옵션이 무시되고 새 장치가 생기지 않습니다. 쓰고 있는 장치는 그대로 두고 다음 중 하나를 고릅니다.

**다음 부팅부터 장치 두 개.** `/etc/modprobe.d/v4l2loopback.conf`에 두 장치를 함께 적고 다시 시작합니다. `/etc/modules-load.d` 파일도 위와 같이 만듭니다. 원래 쓰던 이름과 옵션이 있으면 첫 번째 자리에 그대로 옮기세요.

```text
options v4l2loopback devices=2 exclusive_caps=1,1 card_label="OBS Virtual Camera,AirSub Camera"
```

**지금 하나 더.** 최근 버전의 `v4l2loopback-ctl`은 실행 중에 장치를 더할 수 있습니다. 배포판의 버전에 따라 없을 수 있으니 `v4l2loopback-ctl --help`에 `add`가 있는지, 옵션 이름이 같은지 먼저 확인하세요. 이 장치는 다시 시작하면 사라집니다.

```sh
sudo v4l2loopback-ctl add -n "AirSub Camera" -x 1
```

### 내리기

장치를 쓰는 프로그램을 모두 닫은 뒤 실행합니다. OBS용을 포함해 v4l2loopback 장치가 모두 사라집니다.

```sh
sudo modprobe -r v4l2loopback
```

다시 부팅해도 불러오지 않게 하려면 위에서 만든 두 파일도 지웁니다.

## 시작하기

실제 카메라를 쓰려면 `/dev/videoN`을 열 수 있어야 합니다. 로그인한 데스크톱 사용자는 보통 가능합니다. 권한 오류가 나면 사용자가 `video` 그룹에 있는지 확인하세요.

먼저 카메라 없이 시험 화면으로 확인합니다.

```toml
[output]
camera = true

[camera]
device = "test"
```

**airsub를 먼저 실행하고** 브라우저나 회의 앱, OBS에서 "AirSub Camera"를 고르면, 색 막대 위로 흰 선이 움직입니다. `exclusive_caps=1`인 장치는 airsub가 영상을 보내는 동안에만 카메라로 보입니다. 앱을 먼저 켰다면 페이지를 새로 고치거나 앱을 다시 시작하세요. OBS에서는 "비디오 캡처 장치 (V4L2)" 소스를 씁니다.

잘 나오면 실제 카메라로 바꿉니다.

```sh
airsub --list-cameras
```

```text
usb-046d_HD_Pro_Webcam_C920-video-index0  HD Pro Webcam C920 (/dev/video0)
```

맨 앞의 ID를 `camera.device`에 적습니다.

| `camera.device` | 뜻 |
| --- | --- |
| `"default"` | 컬러 영상을 보내는 첫 번째 실제 카메라. 가상 카메라와 적외선 카메라는 고르지 않습니다. |
| 목록의 ID | 그 카메라. 다시 꽂아도 바뀌지 않으므로 가장 확실합니다. |
| 카메라 이름 | 같은 이름이 둘 이상이면 고르지 않고 오류로 알려 줍니다. |
| `"/dev/video0"` | 그 번호의 장치. 번호는 꽂는 순서에 따라 바뀔 수 있습니다. |
| `"test"` | 시험 화면. 카메라를 열지 않습니다. |

지정한 카메라가 없으면 다른 카메라로 바꾸지 않고 오류를 냅니다. 이름이 "AirSub Camera"인 장치는 목록에 나오지 않고 입력으로 고를 수도 없습니다. 출력과 같은 장치도 입력으로 쓸 수 없습니다.

## 출력 장치를 지키는 규칙

- 드라이버가 v4l2loopback인 장치에만 씁니다. 실제 카메라나 일반 파일의 경로를 적으면 아무것도 쓰지 않고 끝냅니다.
- `auto`는 이름이 다른 v4l2loopback 장치를 쓰지 않습니다. OBS용 장치만 있으면 오류로 알려 줍니다.
- 이름이 "AirSub Camera"인 장치가 둘 이상이면 고르지 않습니다. `camera.output`에 `/dev/videoN`으로 적으세요.
- 다른 프로그램이 이미 영상을 보내고 있는 장치는 쓰지 않습니다.

## PipeWire로 내보내기

커널 모듈을 설치할 수 없을 때 씁니다. PipeWire 카메라를 읽는 프로그램에서만 보이고, 브라우저는 설정을 바꿔야 할 수 있습니다.

```toml
[camera]
output = "pipewire"
```

`airsub --output camera --camera-output pipewire`로 실행할 때만 바꿀 수도 있습니다.

**V4L2와 함께.** Chrome과 Fedora의 카메라 앱처럼 종류가 다른 앱을 하나씩 동시에 쓸 때는 `v4l2+pipewire`를 지정합니다. [v4l2loopback 준비](#v4l2loopback-준비)도 되어 있어야 합니다.

```sh
airsub --output camera --camera-output v4l2+pipewire
```

두 출력을 모두 연 다음에 실제 카메라를 켭니다. 하나라도 열지 못하면 카메라를 켜지 않고 끝내며, 실행 중에 한쪽이 끊겨도 오류로 끝냅니다. PipeWire 앱의 목록에 "AirSub Camera"가 둘 나오면 하나는 v4l2loopback 장치일 수 있습니다. 그것을 고르면 V4L2 앱과 충돌하므로 다른 쪽을 고르세요.

**라이브러리.** `libpipewire-0.3.so.0`을 카메라 출력을 시작할 때 불러옵니다. Fedora와 Ubuntu 데스크톱에는 보통 이미 있고, 없으면 `pipewire-libs`(Fedora)나 `libpipewire-0.3-0t64`(최근 Ubuntu, 이전 버전은 `libpipewire-0.3-0`) 패키지에 있습니다. 빌드할 때와 다른 출력을 쓸 때는 필요 없습니다.

**OBS.** 소스 추가에서 PipeWire 비디오 캡처 장치를 고르고 "AirSub Camera"를 선택합니다. 이름은 "Video Capture Device (PipeWire)"처럼 보이고, OBS 버전에 따라 베타로 표시되거나 없을 수 있습니다. 목록에 장치가 있지만 영상이 나오지 않으면 **비디오 형식**을 열어 AirSub의 설정과 해상도가 같은 YUY2를 선택합니다. 테스트 환경에서는 형식을 고르지 않으면 영상 연결이 실패했습니다.

**브라우저.** PipeWire 카메라를 쓰도록 되어 있어야 합니다. 설정 이름과 기본값은 버전마다 다릅니다.

- Firefox: `about:config`의 `media.webrtc.camera.allow-pipewire`
- Chrome, Chromium 계열: `chrome://flags`의 `enable-webrtc-pipewire-camera`

브라우저는 카메라 포털(`xdg-desktop-portal`)을 거쳐 연결하므로 WirePlumber와 포털이 실행 중이어야 하고, 처음에 권한을 묻는 창이 뜰 수 있습니다.

## 영상 형식

- **입력.** YUYV, NV12, I420(YU12), MJPEG을 읽습니다. 설정한 크기를 먼저, 그다음 속도를 맞춥니다. 다만 초당 24장에 못 미치는 형식은 다른 형식이 있으면 피합니다. 조건이 같으면 압축하지 않은 형식을 고릅니다.
- **크기가 다를 때.** 비율을 지키며 늘리거나 줄이고 남는 곳은 검게 채웁니다.
- **v4l2loopback 출력.** 설정한 크기의 YUYV입니다.
- **PipeWire 출력.** BGRx와 YUY2를 설정한 크기와 속도로 제공하고, 받는 프로그램이 둘 중 하나를 고릅니다. BGRx면 PipeWire의 버퍼에 바로 합성합니다.

## 지연과 부하

- 화면을 쌓아 두지 않습니다. 새 화면이 오면 바로 합성해 보내고, 밀리면 오래된 화면을 버리고 최신 화면만 씁니다.
- 설정한 속도로 보내되 카메라의 박자를 따라갑니다. 카메라가 더 느리면(어두운 곳에서 흔합니다) 마지막 화면에 최신 자막을 다시 그려 보냅니다.
- v4l2loopback에는 보는 프로그램이 없어도 계속 보냅니다. 그래야 브라우저의 목록에 카메라로 나옵니다. 실제 카메라가 준비될 때까지는 검은 화면입니다.
- PipeWire에서는 보는 프로그램이 있을 때만 변환하고 합성합니다.
- `v4l2+pipewire`에서도 카메라를 한 번만 열고 화면마다 한 번만 합성합니다. PipeWire에는 보는 프로그램이 있을 때만 합성한 화면을 복사해 보냅니다.
- 실제 카메라는 어느 출력에서나 airsub가 실행되는 동안 계속 켜져 있어 표시등도 켜집니다.
- MJPEG 해독은 CPU를 씁니다. 부담되면 크기나 속도를 낮추세요.

## 문제가 생겼을 때

| 증상 | 확인할 것 |
| --- | --- |
| `v4l2loopback is not loaded` | [불러오기](#2-불러오기)의 `modprobe`를 실행했는지. 다시 시작할 때마다 나오면 [부팅할 때마다 불러오기](#3-부팅할-때마다-불러오기)를 하세요. |
| `none of its devices is called "AirSub Camera"` | 모듈이 다른 용도로 올라와 있습니다. [이미 쓰고 있을 때](#이미-쓰고-있을-때)를 보세요. |
| `several devices are called "AirSub Camera"` | 오류에 나온 경로 중 하나를 `camera.output`에 적으세요. |
| `another program is already sending pictures to it` | 다른 airsub나 OBS의 가상 카메라가 이 장치에 쓰고 있는지. 그런 프로그램이 없으면 장치의 `keep_format` 설정이 켜져 있는지도 확인하세요. |
| `no permission to write to it` | 사용자가 `video` 그룹에 있는지. 그룹을 바꾼 뒤에는 다시 로그인해야 합니다. |
| `it is fixed to 1920x1080 ...` | 장치를 보고 있던 프로그램 때문에 이전 크기가 남아 있습니다. 그 프로그램을 닫거나 `camera.width`, `camera.height`를 맞추세요. |
| 브라우저 목록에 "AirSub Camera"가 없음 | airsub가 실행 중인지, `exclusive_caps`에 관한 경고가 나왔는지. 둘 다 괜찮으면 페이지를 새로 고치거나 브라우저를 다시 시작하세요. |
| `another program is using the camera` | V4L2 카메라는 한 프로그램만 쓸 수 있습니다. 다른 회의 앱이나 OBS가 실제 카메라를 잡고 있는지 확인하세요. |
| V4L2 앱 하나에서는 나오는데 다른 앱에서는 사용 중이라고 나옴 | 두 앱이 같은 v4l2loopback 장치를 읽고 있는지. 한쪽을 닫으세요. 한쪽이 PipeWire 앱이면 `v4l2+pipewire`를 쓰세요. |
| Fedora의 카메라 앱에 사용 중인 원본 카메라만 보임 | `--camera-output pipewire`나 `v4l2+pipewire`로 실행하고 "AirSub Camera"를 고르세요. |
| `cannot connect to PipeWire` | PipeWire가 실행 중인지: `systemctl --user status pipewire` |
| PipeWire로 보내는데 목록에 없음 | 앱이 PipeWire 카메라를 지원하는지. `wpctl status`의 Video 항목에 보이면 airsub 쪽은 정상입니다. |
| 노트북 내장 카메라가 목록에 없음 | 아래 한계의 MIPI 카메라일 수 있습니다. |
| 화면이 검게 바뀜 | 카메라가 빠졌거나 5초 동안 영상을 보내지 않았습니다. 같은 카메라가 돌아오면 저절로 이어집니다. |

`airsub --verbose`로 실행하면 고른 형식과 연결 상태를 더 자세히 볼 수 있습니다.

## 한계

- 최근 노트북의 MIPI 카메라(Intel IPU6 등)처럼 libcamera나 PipeWire를 거쳐야만 쓸 수 있는 카메라는 입력으로 쓸 수 없습니다. 다중 평면(multiplanar) V4L2 장치도 지원하지 않습니다.
- 받는 프로그램이 설정과 다른 크기나 속도만 고집하면 PipeWire에서 연결되지 않습니다. 가장 무난한 값은 1280x720, 30입니다.
- `pipewire`와 `v4l2+pipewire` 출력은 PipeWire가 다시 시작되면 오류로 끝나므로 airsub를 다시 실행해야 합니다.
- 소리는 다루지 않습니다. 회의 앱의 마이크는 평소처럼 고르세요.

## 개발

| 경로 | 내용 |
| --- | --- |
| `src/camera/linux.rs` | 전체 흐름, 속도 조절, 분리와 재연결 |
| `src/camera/linux/devices.rs` | 카메라 찾기와 고르기 |
| `src/camera/linux/capture.rs` | 형식 고르기, 드라이버 메모리에서 바로 읽기 |
| `src/camera/linux/v4l2.rs` | 커널 인터페이스 |
| `src/camera/linux/convert.rs` | 색 변환, MJPEG, 크기 조절 |
| `src/camera/linux/loopback.rs` | v4l2loopback 장치 찾기와 출력 |
| `src/camera/linux/pipewire.rs`, `pod.rs` | PipeWire 출력 |

`cargo test camera::linux`는 카메라, v4l2loopback, PipeWire를 쓰지 않습니다. 실제 출력은 따로 확인합니다. 아래 테스트는 시험 화면을 12초 동안 보내므로, 그사이에 받는 프로그램을 연결해 확인합니다. PipeWire는 받는 프로그램이 없으면 실패합니다.

```sh
AIRSUB_TEST_CAMERA_OUTPUT=v4l2 cargo test live_output -- --ignored --nocapture

# 크기와 속도도 정할 수 있습니다. 출력은 pipewire, v4l2+pipewire, /dev/videoN도 됩니다.
AIRSUB_TEST_CAMERA_OUTPUT=pipewire AIRSUB_TEST_CAMERA_WIDTH=1920 AIRSUB_TEST_CAMERA_HEIGHT=1080 \
  AIRSUB_TEST_CAMERA_FPS=60 cargo test --release live_output -- --ignored --nocapture
```
