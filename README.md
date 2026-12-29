# airsub

방송과 화상 회의용 실시간 자막입니다. 마이크 음성을 PC에서 바로 인식해 화면 맨 위에 띄우고, 원하면 번역도 함께 보여 줍니다. 자막을 입힌 카메라 영상을 가상 카메라 **AirSub Camera**로 내보내 OBS나 화상 회의에서 고를 수도 있습니다.

- **순수 Rust, 웹뷰 없음.** 창, 글자, 배경을 CPU로 직접 그립니다.
- **방송을 방해하지 않습니다.** 클릭은 아래 창으로 통과하고, 포커스를 가져가지 않으며, 작업 표시줄에도 나타나지 않습니다.
- **카메라는 켤 때만 씁니다.** 처음에는 화면 오버레이만 나옵니다. 카메라 출력을 고르기 전에는 카메라를 열지 않고 권한도 묻지 않습니다.
- **위치는 마우스로 정합니다.** 화면과 카메라의 자막 위치를 미리 보기에서 끌어 따로 정합니다.
- **기본은 완전 로컬입니다.** 번역을 켜기 전에는 네트워크를 쓰지 않습니다. 모델은 `airsub models download`를 실행할 때만 내려받습니다.
- **쉴 때는 쉽니다.** 자막이 바뀔 때만 그리고, 말이 없으면 창을 내리고 음성 감지기만 돌립니다.

```text
마이크 ─▶ 16 kHz 모노 ─▶ tinyasr(VAD + 인식) ─┬─▶ 자막 상태 ─▶ 렌더러 ─┬─▶ 오버레이
 cpal       rubato          전용 스레드        └─▶ 번역(선택) ──┘         │
                                                   전용 스레드            ▼ 최신 자막 그림 한 장
                              카메라(선택) ───────────────────────▶ 합성 ─▶ AirSub Camera
                                                                   전용 스레드
```

## 먼저 화면만 확인하기

마이크, 모델, 네트워크 없이 정해진 자막을 띄웁니다. `Ctrl+C`로 끝냅니다.

```sh
cargo run --release -- --demo
cargo run --release -- --demo --exit-after 20    # 20초 뒤 자동 종료
cargo run --release -- --demo --output camera    # 시험 화면에 자막을 입혀 가상 카메라로 내보내기
```

`--demo`는 카메라 출력을 켜도 실제 카메라를 열지 않고 시험 화면을 씁니다. 실제 카메라로 보려면 `--camera-device default`를 함께 적습니다.

## 설치

Rust 1.89 이상이 필요합니다.

| 운영체제 | 추가로 필요한 것 |
| --- | --- |
| Fedora | `sudo dnf install gcc pkgconf-pkg-config alsa-lib-devel` |
| Ubuntu, Debian | `sudo apt install build-essential pkg-config libasound2-dev` |
| Windows | MSVC 빌드 도구 또는 MinGW-w64 |
| macOS | Xcode 명령줄 도구(`xcode-select --install`) |

```sh
cargo build --release    # 결과: target/release/airsub
```

한국어와 일본어를 표시하려면 해당 글꼴이 설치되어 있어야 합니다. Windows와 macOS에는 기본으로 있습니다. Linux에서는 Noto Sans CJK를 권합니다.

## 시작하기

```sh
airsub models download ko    # 한국어 인식 모델과 음성 감지 모델을 받습니다. 처음 한 번만 하면 됩니다.
airsub                       # 바로 시작합니다. 번역은 꺼져 있습니다.
```

## 출력 고르기

```sh
airsub                       # 화면 오버레이만(기본)
airsub --output camera       # 가상 카메라만. 창을 띄우지 않습니다.
airsub --output both         # 둘 다
```

항상 같은 출력을 쓰려면 설정에 적습니다.

```toml
[output]
screen = true
camera = true
```

| 고를 것 | 목록 보기 | 실행할 때만 | 설정 |
| --- | --- | --- | --- |
| 마이크 | `airsub --list-devices` | `--audio-device "이름"` | `audio.device` |
| 카메라 | `airsub --list-cameras` | `--camera-device "이름"` | `camera.device` |
| 가상 카메라 | | `--camera-output auto` | `camera.output` |
| 모니터 | | `--monitor 1` | `overlay.monitor` |

## 가상 카메라

airsub를 카메라 출력으로 실행한 다음, OBS의 비디오 캡처 장치나 브라우저, 화상 회의의 카메라 설정에서 **AirSub Camera**를 고릅니다. OBS나 ffmpeg를 거치지 않고, 브라우저 설정도 바꾸지 않습니다. 대신 운영체제마다 처음 한 번 준비가 필요합니다.

| 운영체제 | 처음 한 번 | `auto`가 쓰는 것 | 직접 고르기 |
| --- | --- | --- | --- |
| [Linux](docs/camera-linux.md) | v4l2loopback을 설치하고 이름이 `AirSub Camera`인 장치를 만듭니다. | V4L2 | `v4l2`, `/dev/videoN`, `pipewire`, `v4l2+pipewire` |
| [Windows 11](docs/camera-windows.md) | 관리자 권한으로 `install.ps1`을 실행합니다. | Media Foundation 가상 카메라 | `mf`, `directshow` |
| [Windows 10](docs/camera-windows.md) | 관리자 권한으로 `install.ps1`을 실행합니다. | DirectShow 필터 | `directshow` |
| [macOS](docs/camera-macos.md) | 카메라 확장을 빌드하고 서명해 설치합니다. | 카메라 확장 | |

Linux와 Windows 11에서는 airsub가 카메라로 내보내는 동안에만 목록에 나타나므로 **airsub를 먼저 실행**하세요. 준비가 안 되어 있으면 실제 카메라를 켜기 전에 이유와 방법을 알리고 끝납니다. 알리지 않고 다른 방식으로 바꾸지 않습니다.

Linux에서 Fedora의 카메라 앱처럼 PipeWire 카메라를 읽는 앱에는 `pipewire`를 씁니다. Chrome 같은 V4L2 앱 하나와 PipeWire 앱 하나를 동시에 쓸 때는 `v4l2+pipewire`를 고르세요. 자세한 내용은 [Linux 안내](docs/camera-linux.md#어느-출력을-쓸까요)에 있습니다.

```toml
[camera]
device = "default"        # "test"는 카메라 없이 쓰는 시험 화면
output = "auto"           # 위 표의 값으로 직접 고를 수도 있습니다.
width = 1920
height = 1080
fps = 60
show_original = true
show_translation = true
text_scale = 1.0          # 카메라 자막만 키우거나 줄이기
```

- **크기.** 기본값은 1280×720, 30 fps입니다. 3840×2160, 60 fps까지 적을 수 있지만 실제로 되는 조합은 카메라와 운영체제에 달려 있습니다. 자막 크기는 해상도를 바꿔도 화면에서 같은 비율을 차지합니다.
- **지연.** 카메라 영상은 음성 인식이나 번역을 기다리지 않습니다. 밀린 영상은 버리고 최신 것만 내보냅니다. 자막은 바뀔 때만 그려 두고, 영상마다 자막이 있는 부분에만 덧씌웁니다.
- **보여 줄 언어.** `[overlay]`와 `[camera]`에 각각 `show_original`과 `show_translation`이 있습니다. 예를 들어 화면에는 원문만, 카메라에는 번역만 보일 수 있습니다. 번역만 켜 두면 번역이 도착한 문장부터 나타납니다.
- **카메라 선택.** 이름을 적은 카메라를 찾지 못하면 다른 카메라로 바꾸지 않고 오류로 끝납니다. 가상 카메라를 더 내보낼 수 없을 때도 이유를 알리고 끝냅니다.

## 자막 위치 정하기

```sh
airsub position screen       # 화면 오버레이
airsub position camera       # 가상 카메라
```

실제 화면이나 카메라와 비율이 같은 미리 보기 창이 열립니다. 자막을 마우스로 끌어 옮기고 저장하면 설정 파일에 적힙니다. 마이크, 카메라, 모델은 필요하지 않습니다.

| 키 | 동작 |
| --- | --- |
| 화살표, `Shift`+화살표 | 실제 화면 기준으로 1픽셀, 10픽셀씩 옮기기 |
| `C` | 좌우 가운데로 |
| `T` | 긴 자막과 짧은 자막으로 번갈아 확인하기 |
| `R` | 기본 위치로 |
| `Enter`, `Ctrl`+`S` | 저장하고 닫기 |
| `Esc` | 저장하지 않고 닫기 |

끌 때는 가운데 근처에서 가운데로 맞춰집니다. `Shift`를 누르고 끌면 맞추지 않습니다.

- **저장할 때만 파일을 고칩니다.** 위치 두 항목만 바꾸고 주석과 다른 설정은 그대로 둡니다. `--config my.toml`을 함께 적으면 그 파일에 저장합니다.
- **실행 중인 airsub에도 적용됩니다.** 다시 시작하지 않아도 다음에 자막이 바뀔 때 새 위치로 옮겨 갑니다. 다른 설정은 다시 시작해야 적용됩니다.

숫자를 직접 적어도 됩니다.

```toml
[overlay]
position_x = 0.5             # 0.0 왼쪽 끝, 0.5 가운데, 1.0 오른쪽 끝
position_y = "margin_top"    # 위에서 margin_top만큼 아래. 또는 0.0 위쪽 끝 ~ 1.0 아래쪽 끝

[camera]
position_x = 0.5
position_y = 0.95
```

값은 화면에서 자막 상자를 뺀 나머지 공간의 비율입니다. 그래서 자막이 길어지거나 해상도가 달라져도 밖으로 나가지 않고, 아래쪽에 둔 자막은 위로 늘어납니다.

## 파일 위치

설정과 모델은 홈 폴더의 `.airsub`에 모여 있습니다. Linux와 macOS는 `~/.airsub`, Windows는 `%USERPROFILE%\.airsub`이고 안쪽 구성은 같습니다.

```text
.airsub/
├── config.toml              설정
├── models/
│   ├── asr/                 음성 인식 모델: ko.tzf, ja.tzf, en-es-it-pt.tzf 등
│   ├── vad/                 음성 감지 모델: silero_vad.onnx
│   └── translate/           나중을 위해 비워 둔 폴더
└── cache/                   나중을 위해 비워 둔 폴더
```

`airsub`나 `airsub models` 명령을 처음 실행하면 폴더와 기본 설정 파일을 만듭니다. 이미 있는 파일은 바꾸지 않습니다. `--help`, `--version`, `--list-devices`, `--list-cameras`는 아무것도 만들지 않습니다. Ollama의 번역 모델은 Ollama가 따로 관리합니다.

### 이전 버전에서 쓰던 파일

예전 위치의 설정과 모델도 그대로 쓸 수 있습니다. airsub가 옮기거나 지우지 않고, 고치는 것은 `airsub position`에서 저장할 때 위치 항목뿐입니다. 예전 파일을 쓸 때는 시작하면서 그 경로를 알려 줍니다.

| 운영체제 | 예전 설정 | 예전 모델 폴더 |
| --- | --- | --- |
| Linux | `~/.config/airsub/config.toml` | `~/.local/share/airsub/models` |
| macOS | `~/Library/Application Support/ai.saeroun.airsub/config.toml` | `~/Library/Application Support/ai.saeroun.airsub/models` |
| Windows | `%APPDATA%\saeroun\airsub\config\config.toml` | `%APPDATA%\saeroun\airsub\data\models` |

- **설정.** `.airsub/config.toml`이 없고 예전 설정이 있으면 예전 설정을 읽습니다. 이때는 새 기본 설정을 만들지 않습니다. 둘 다 있으면 새 위치의 설정만 읽습니다.
- **모델.** `asr.model`이나 `asr.vad_model`을 생략하거나 `""`로 두면, 예전 폴더에 `model.tzf`나 `silero_vad.onnx`가 있을 때 그 파일을 씁니다. 새로 만드는 설정에도 이 경우에는 `""`를 적으므로 쓰던 모델이 바뀌지 않습니다. `model.tzf`가 어떤 언어의 모델인지는 추측하지 않습니다.

새 위치로 옮기려면 설정 파일을 `.airsub/config.toml`로, 모델을 `.airsub/models/asr/`와 `.airsub/models/vad/`로 복사하고 `model = "model.tzf"`, `vad_model = "silero_vad.onnx"`로 적습니다. 상대 경로는 설정 파일의 위치가 기준이므로, 설정에 상대 경로가 있었다면 함께 고치세요.

## 모델

```sh
airsub models list               # 설치된 모델과 설정이 가리키는 파일. 네트워크를 쓰지 않습니다.
airsub models download ko        # 한국어
airsub models download ja        # 일본어
airsub models download en        # 영어, 스페인어, 이탈리아어, 포르투갈어(en-es-it-pt)
```

이름 대신 언어 코드만 적어도 됩니다. 예를 들어 `de`는 `fr-de`를 받습니다. 없는 이름을 적으면 받을 수 있는 모델을 모두 보여 줍니다.

**받은 모델을 쓰려면 설정에서 고릅니다.** 내려받기는 설정을 바꾸지 않습니다. 기본값은 `ko.tzf`입니다.

```toml
[asr]
model = "ja.tzf"
languages = ["ja"]    # 또는 []
```

| `asr.model`, `asr.vad_model`에 적는 값 | 뜻 |
| --- | --- |
| `"ja.tzf"`처럼 이름만 | `.airsub/models/asr/`(VAD는 `vad/`) 안의 파일. 거기에 없고 설정 파일 옆에 있으면 그 파일. 예전 위치의 설정에서는 설정 파일 옆을 먼저 찾습니다. |
| `"./ja.tzf"`, `"models/ja.tzf"`처럼 폴더까지 | 설정 파일을 기준으로 한 상대 경로 |
| 절대 경로 | 그 파일 |

직접 구한 모델은 압축을 풀어 `.airsub/models/asr/`에 넣고 이름을 적으면 됩니다. 모델마다 지원하는 언어가 정해져 있어, `asr.languages`에 모델에 없는 언어를 적으면 쓸 수 있는 언어를 알려 주고 끝납니다.

### 받는 곳과 검증

모델은 tinyasr의 공개 포크 [saeroun-ai/tinyasr](https://github.com/saeroun-ai/tinyasr/tree/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models)의 커밋 `8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0`에서만 받습니다. airsub가 쓰는 tinyasr 0.1.0에 맞춰 고정한 버전입니다.

- 모델 하나는 압축된 크기로 30~40 MB입니다. 받으면서 압축을 풀기 때문에 메모리를 많이 쓰지 않습니다.
- 크기와 Git 객체 ID(SHA-1)를 모든 파일에서 확인합니다. `ko`, `ja`, `en-es-it-pt`, `silero_vad`는 압축을 푼 내용의 SHA-256도 확인합니다. 확인이 끝난 파일만 제 이름으로 저장합니다.
- 이미 있는 파일은 덮어쓰지 않습니다. 같은 명령을 다시 실행하면 빠진 파일만 받습니다. SHA-256을 아는 파일은 내용도 다시 확인해, 다르면 그대로 두고 알려 줍니다.

## 라이선스

airsub 전체에 [GPL-3.0-or-later](LICENSE)를 적용합니다. 어떠한 보증도 제공하지 않습니다. 실행 파일에 정적으로 링크되는 [tinyasr](https://github.com/dkaraush/tinyasr#license)와 [포크](https://github.com/saeroun-ai/tinyasr)에서 받는 음성 인식 모델도 같은 라이선스입니다.

- **사용은 자유입니다.** 수익을 내는 방송을 포함해 어떤 목적으로든 쓸 수 있습니다. 비상업적 용도로 제한하지 않습니다.
- **배포는 무료든 유료든 할 수 있습니다.** 원본이든 수정본이든 실행 파일을 배포할 때는 GPL 조건을 지켜야 합니다. 라이선스 사본과 저작권 고지를 함께 제공하고, 받는 사람이 그 실행 파일에 대응하는 전체 소스 코드도 GPL에 따라 받을 수 있게 해야 합니다. 수정본에는 수정한 사실과 날짜를 표시합니다. 절차는 [배포 안내](DISTRIBUTING.md)에 있습니다.
- **제3자 구성 요소에는 각각의 라이선스가 적용됩니다.** 따로 내려받는 Silero VAD는 MIT 라이선스입니다. 출처와 학습 데이터는 [NOTICE.md](NOTICE.md)에 정리했습니다.

`airsub --license`를 실행하면 라이선스 전문과 주요 출처를 볼 수 있습니다.

## 사용법

```sh
airsub                          # 기본 설정 파일로 실행
airsub --config my.toml         # 다른 설정 파일
airsub models list              # 설치된 모델
airsub models download ko       # 모델 내려받기
airsub --list-devices           # 마이크 목록
airsub --list-cameras           # 카메라 목록
airsub --output both            # 화면과 가상 카메라에 함께 출력: screen, camera, both
airsub position screen          # 자막 위치를 마우스로 정하기: screen, camera
airsub --backend x11            # 오버레이 방식 지정: auto, windows, macos, wayland, x11
airsub --verbose                # 자세한 로그. 자막 내용과 키는 출력하지 않습니다.
```

오버레이는 클릭할 수 없고 가상 카메라에는 창이 없으므로 실행한 터미널에서 `Ctrl+C`를 누르거나 프로세스에 `SIGTERM`을 보내 끝냅니다.

## 설정

`.airsub/config.toml`을 고칩니다. 처음 만들어지는 내용은 [`config.example.toml`](config.example.toml)과 같고, 모든 항목과 기본값이 있습니다. 필요한 부분만 적으면 됩니다. 오타가 있는 항목은 무시하지 않고 오류로 알려 줍니다.

### 한국어 방송, 번역 없음

```toml
[asr]
languages = ["ko"]
```

### Ollama로 영어 번역(로컬)

```toml
[asr]
languages = ["ko"]

[translate]
provider = "ollama"
model = "gemma3:4b"
target = "en"
```

첫 요청은 모델을 메모리에 올리느라 시간 제한(기본 5초)을 넘길 수 있습니다. 방송 전에 `ollama run gemma3:4b`로 미리 올려 두거나 `timeout_ms`를 늘리세요.

### DeepL

```toml
[translate]
provider = "deepl"
source = "ko"
target = "en"
```

```sh
DEEPL_API_KEY=... airsub
```

### OpenAI 또는 호환 서버

```toml
[translate]
provider = "openai"
model = "사용할-모델"
target = "ja"
# base_url = "http://127.0.0.1:8000/v1"   # llama.cpp, vLLM 등
# api_key_env = "MY_SERVER_KEY"           # 호환 서버에 키가 필요할 때만
```

키는 환경 변수에서만 읽으며 설정 파일에는 적을 수 없습니다. `OPENAI_API_KEY`와 `DEEPL_API_KEY`는 각 서비스의 공식 주소에만 보냅니다. `base_url`을 다른 서버로 바꾸면 키 없이 요청하고, 그 서버에 키가 필요하면 `api_key_env`에 변수의 **이름**을 적습니다(DeepL 호환 서버는 필수). DeepL과 OpenAI를 쓰면 인식된 문장이 해당 서비스로 전송됩니다.

### 번역 동작

- 원문은 번역을 기다리지 않고 바로 나옵니다. 번역은 도착하는 대로 짝이 되는 원문 아래에 붙습니다.
- 확정된 문장만 번역합니다. `partials = true`이면 말하는 중인 문장도 잠시 멈출 때마다 번역하고, 문장이 바뀌면 이전 요청을 취소합니다.
- 실패하거나 시간이 넘은 문장은 원문만 남습니다. 다시 시도하지 않습니다.
- 키가 거부되거나 사용량이 끝나면 한 번 알리고, 기다리던 요청을 모두 취소한 뒤 번역만 끕니다. 원문은 계속 나오며, 번역은 다시 실행해야 켜집니다.

## 운영체제별 동작과 한계

| 환경 | 방식 | 알아 둘 점 |
| --- | --- | --- |
| Windows | `UpdateLayeredWindow` 레이어드 창 | 전체 화면 **독점** 모드 게임 위에는 뜨지 않습니다. 테두리 없는 창 모드를 쓰세요. |
| macOS | 비활성 `NSPanel`, 모든 스페이스 | 터미널에서 실행하면 터미널 앱에 마이크 권한을 줘야 합니다. |
| Wayland(KDE, Sway, Hyprland 등) | wlr-layer-shell | 소수 배율에서는 정수 배율로 그린 뒤 컴포지터가 줄입니다. |
| GNOME Wayland | XWayland의 X11 창으로 자동 전환 | GNOME은 layer-shell을 지원하지 않습니다. |
| X11 | 32비트 ARGB 창, softbuffer | 투명하게 보이려면 컴포지터(picom 등)가 켜져 있어야 합니다. |

- **방송 화면에 담기.** 자막이 입혀진 영상이 필요하면 가상 카메라를 쓰세요. 오버레이는 보통의 창이므로 OBS의 화면(디스플레이) 캡처에는 나오고, 게임이나 창 캡처에는 나오지 않습니다.
- **마이크.** Windows는 WASAPI, macOS는 CoreAudio, Linux는 ALSA를 씁니다. PipeWire와 PulseAudio 환경에서는 ALSA 플러그인(`pipewire-alsa` 등)을 거쳐 연결됩니다. 마이크가 빠지면 다시 연결될 때까지 재시도합니다.
- **위치.** `margin_top`은 메뉴 막대나 패널을 피한 곳에서 시작합니다(macOS, Wayland). 숫자로 정한 위치는 화면 전체를 기준으로 하므로 패널 위에 겹칠 수 있습니다.
- **글꼴.** COLRv1 형식의 컬러 이모지는 그리지 못해 빈칸이 됩니다. 최근 Fedora의 Noto Color Emoji가 여기에 해당합니다.
- **지연.** 인식기는 음성을 0.32초 단위로 처리합니다. 말하는 중인 문장은 다시 인식하면서 바뀔 수 있습니다.
- **CPU가 부족할 때.** `low_cpu = true`, `beam = 1`을 켜고 `languages`를 하나로 줄이세요.

### 오버레이는 X11에서만 softbuffer를 씁니다

이 오버레이에는 픽셀마다 다른 투명도가 꼭 필요한데, softbuffer의 공통 API는 상위 8비트를 예약해 두어 알파를 보장하지 않습니다. 다만 0.4.8의 X11 구현은 32비트 창에 픽셀 값을 그대로 전달하므로, X11에서는 이 동작에 의존하고 버전을 `=0.4.8`로 고정했습니다. 버전을 올릴 때는 이 동작을 다시 확인해야 합니다. 나머지 플랫폼은 알파를 보존하는 네이티브 경로를 씁니다. 위치 편집기는 불투명한 보통 창이어서 모든 운영체제에서 softbuffer로 그립니다.

## 개발

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo check --target x86_64-pc-windows-gnu
cargo check --target aarch64-apple-darwin
```

테스트는 마이크, 화면, 외부 네트워크를 쓰지 않고 실제 홈 폴더를 건드리지 않습니다. 렌더러 테스트에는 한국어와 일본어 글꼴이 필요합니다. 카메라 테스트는 만들어 낸 영상만 씁니다. 따로 실행하는 테스트도 있습니다.

```sh
# target/에 자막 그림(render-preview.png)과 위치 편집기 그림(editor-*.png)을 저장합니다.
cargo test preview -- --ignored

# X11 창이 뜨고, 사라지고, 다시 뜨는지 확인합니다. Xvfb가 필요합니다.
xvfb-run -a cargo test x11_window -- --ignored

# 내려받은 모델로 인식합니다. WAV는 16 kHz, 모노, 16비트입니다.
AIRSUB_TEST_CONFIG=$PWD/config.toml AIRSUB_TEST_WAV=$PWD/speech.wav \
  cargo test real_models -- --ignored --nocapture
```

| 경로 | 내용 |
| --- | --- |
| `src/paths.rs` | `.airsub` 폴더, 예전 위치, 모델 경로 해석 |
| `src/models.rs` | 모델 목록, 내려받기와 검증 |
| `src/audio/` | 마이크 캡처, 16 kHz 변환 |
| `src/asr/` | tinyasr 스레드, 무음 구간 차단 |
| `src/translate/` | `Translator` 트레이트, 요청 관리, OpenAI 호환 및 DeepL |
| `src/subtitle.rs` | 화면에 남길 문장, 원문과 번역의 짝, 사라지는 시점 |
| `src/render/` | 글자 배치와 그리기 |
| `src/overlay/` | 공통 제어(`Controller`)와 플랫폼별 창 |
| `src/camera/` | 가상 카메라: 공통 합성과 스레드, 플랫폼별 입출력 |
| `src/position.rs` | 자막 위치 계산, 설정 파일에 저장하고 다시 읽기 |
| `src/editor/` | 위치 편집기 창 |

번역 서비스를 추가하려면 `Translator`를 구현하고 `translate::build`에서 만들어 주면 됩니다.
