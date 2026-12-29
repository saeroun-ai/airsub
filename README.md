<h1 align="center">
  <img src="assets/airsub.svg" width="112" height="112" alt=""><br>
  airsub
</h1>

<p align="center">
  <strong>한국어</strong> · <a href="README.ja.md">日本語</a> · <a href="README.en.md">English</a>
</p>

airsub는 마이크로 들어오는 말을 실시간 자막으로 보여 줍니다. 자막을 화면에 띄우거나 웹캠 영상에 넣어 OBS와 화상 회의에서 쓸 수 있습니다. 음성 인식은 내 컴퓨터에서 처리하며 번역은 선택 사항입니다.

## 설치하고 자막 미리 보기

[릴리스 페이지](https://github.com/saeroun-ai/airsub/releases)에서 운영체제에 맞는 압축 파일을 받아 풉니다. 해당 파일이 없으면 [소스에서 빌드하는 방법(영어)](docs/development.md#build-from-source)을 참고하세요.

압축을 푼 폴더에서 터미널을 열고 데모를 실행해 보세요. 마이크나 카메라, 음성 인식 모델이 없어도 예시 자막이 나옵니다. 종료하려면 터미널에서 `Ctrl+C`를 누르세요.

| 운영체제 | 데모 실행 | 아래 명령에서 `airsub` 대신 입력할 이름 |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

## 내 목소리로 자막 띄우기

**한국어가 기본값입니다.** 처음 한 번만 `airsub models download ko`로 모델을 받으세요. 이후에는 `airsub`를 실행하고 말하면 화면 위쪽에 자막이 뜹니다. 자막 위를 클릭해도 그 아래 창을 그대로 조작할 수 있습니다.

| 말할 언어 | 모델 내려받기 | `model` | `languages` |
| --- | --- | --- | --- |
| 한국어 | `airsub models download ko` | `"ko.tzf"` | `["ko"]` |
| 일본어 | `airsub models download ja` | `"ja.tzf"` | `["ja"]` |
| 영어 | `airsub models download en` | `"en-es-it-pt.tzf"` | `["en"]` |

모델을 내려받아도 인식 언어는 자동으로 바뀌지 않습니다. 다른 언어로 말하려면 처음 실행할 때 만들어진 설정 파일의 `[asr]`에서 위 두 값을 바꾸세요. 영어 모델은 스페인어(`es`), 이탈리아어(`it`), 포르투갈어(`pt`)도 지원합니다.

- Linux, macOS에서는 `~/.airsub/config.toml`을 엽니다.
- Windows에서는 `%USERPROFILE%\.airsub\config.toml`을 엽니다.

예를 들어 일본어를 쓰려면 다음과 같이 설정합니다. 같은 항목을 추가하면 오류가 나니 기존 값을 수정하세요.

```toml
[asr]
model = "ja.tzf"
languages = ["ja"]
```

설정을 바꿨다면 파일을 저장하고 `airsub`를 다시 실행하세요.

## 자주 쓰는 명령

| 할 일 | 명령 |
| --- | --- |
| 화면에만 표시하기(기본값) | `airsub --output screen` |
| 가상 카메라로만 내보내기 | `airsub --output camera` |
| 화면과 카메라에 함께 표시하기 | `airsub --output both` |
| 마이크 목록을 보고 선택하기 | `airsub --list-devices` → `airsub --audio-device "이름"` |
| 웹캠 목록을 보고 선택하기 | `airsub --list-cameras` → `airsub --output camera --camera-device "이름"` |
| 두 번째 모니터에 표시하기 | `airsub --monitor 1` |
| 화면 자막 위치 바꾸기 | `airsub position screen` |
| 카메라 자막 위치 바꾸기 | `airsub position camera` |

화면과 카메라의 자막 위치는 따로 저장됩니다. 미리 보기에서 자막을 드래그하거나 방향키로 옮기세요. `Enter`로 저장하고 `Esc`로 취소합니다. 저장하면 실행 중인 airsub에도 다음 자막부터 적용됩니다.

`[style]`에서 글자 크기와 색을 바꿀 수 있습니다. 카메라 자막만 키우거나 줄이려면 `[camera]`의 `text_scale`을 조정하세요. 전체 설정은 [config.example.toml](config.example.toml)에서 확인할 수 있습니다.

## OBS와 화상 회의에서 쓰기

화면에만 자막을 띄운다면 이 단계는 건너뛰세요. 다른 앱에 자막이 들어간 영상을 보내려면 먼저 가상 카메라를 준비합니다.

| 환경 | 처음 준비할 일 |
| --- | --- |
| [Windows 10·11](docs/camera-windows.md#install-and-uninstall) | 관리자 권한으로 PowerShell을 열고 압축을 푼 폴더의 `camera`에서 `powershell -ExecutionPolicy Bypass -File .\install.ps1`을 한 번 실행하세요. 평소에는 일반 권한으로 실행합니다. |
| [Linux · Chrome 등](docs/camera-linux.md#set-up-v4l2loopback) | v4l2loopback을 설치하고 이름이 `AirSub Camera`인 장치를 `exclusive_caps=1`로 만드세요. |
| [Linux · Fedora 카메라 등](docs/camera-linux.md#pipewire-output) | PipeWire를 쓰는 앱은 별도 모듈 없이 실행할 수 있습니다. 아래 실행 명령에 `--camera-output pipewire`를 붙이세요. |
| [macOS](docs/camera-macos.md#install-and-activate) | 별도로 서명한 카메라 확장을 설치하고 시스템 설정에서 켜야 합니다. 확장은 배포 파일에 포함되지 않으며 실제 Mac에서 아직 검증하지 않았습니다. |

1. `airsub --output camera`를 먼저 실행하세요. 웹캠 없이 시험하려면 `airsub --demo --output camera`를 쓰세요.
2. OBS나 회의 앱의 카메라 목록에서 **AirSub Camera**를 선택하세요. 실제 웹캠은 airsub가 사용합니다.

Linux에서 Chrome과 Fedora 카메라를 동시에 쓸 때는 위의 v4l2loopback 준비를 마치고 `airsub --output camera --camera-output v4l2+pipewire`로 실행하세요.

## 번역과 개인정보

번역은 기본적으로 꺼져 있습니다. 원문은 바로 표시되고 번역문은 준비되는 대로 그 아래에 붙습니다. 내 컴퓨터에서 영어로 번역하려면 Ollama에 `gemma3:4b` 모델을 받아 두고 설정 파일의 `[translate]`를 수정하세요.

```toml
[translate]
provider = "ollama"
model = "gemma3:4b"
target = "en"
```

| `provider` | 필요한 것 | 인식된 문장을 보내는 곳 |
| --- | --- | --- |
| `ollama` | `model` | 내 PC의 Ollama(기본 주소) |
| `deepl` | 환경 변수 `DEEPL_API_KEY` | DeepL |
| `openai` | `model`, 환경 변수 `OPENAI_API_KEY` | OpenAI |

`target`에는 번역문을 표시할 언어를 지정하세요. 번역을 끄려면 `provider = "none"`으로 바꾸세요. API 키는 설정 파일에 저장하지 마세요. DeepL을 쓴다면 airsub를 실행할 터미널에서 환경 변수로 지정하세요.

- Linux, macOS — `export DEEPL_API_KEY="your-key"`
- Windows PowerShell — `$env:DEEPL_API_KEY = "your-key"`

airsub는 마이크 음성을 외부로 보내지 않습니다. 번역을 끄면 네트워크는 모델을 내려받을 때만 씁니다. DeepL이나 OpenAI를 켜면 인식된 문장이 그 서비스로 전송됩니다.

## 문제 해결

| 증상 | 확인할 것 |
| --- | --- |
| 다른 앱에서 카메라가 사용 중이라고 나옴 | 실제 카메라는 airsub가 쓰고 있습니다. 그 앱에서는 **AirSub Camera**를 고르세요. |
| airsub가 카메라를 열지 못함 | 실제 카메라를 쓰는 다른 앱을 닫고, 운영체제 설정에서 카메라 사용이 허용되어 있는지 확인하세요. |
| 목록에 AirSub Camera가 없음 | 운영체제별 준비를 마쳤는지 확인하세요. airsub를 먼저 실행한 뒤 앱을 다시 시작하거나 페이지를 새로 고치세요. |
| 말해도 자막이 나오지 않음 | `airsub models list`와 `airsub --list-devices`로 모델과 마이크를 확인합니다. macOS에서는 터미널 앱에 마이크 권한이 필요합니다. |
| 게임 위에 자막이 보이지 않음 | Windows의 독점 전체 화면 위에는 표시할 수 없습니다. 게임을 테두리 없는 창 모드로 바꾸세요. |
| OBS 창 캡처나 게임 캡처에 자막이 없음 | 화면 자막은 별도 창입니다. 디스플레이 캡처나 AirSub Camera를 쓰세요. |
| Linux에서 한글이나 일본어가 깨짐 | Noto Sans CJK 글꼴을 설치하세요. |
| Linux X11에서 배경이 투명하지 않음 | picom 같은 컴포지터를 켜세요. |
| CPU 사용량이 높음 | `[asr]`에서 `low_cpu = true`, `beam = 1`로 바꾸고 `languages`를 한 언어로 줄이세요. |

이전 버전의 설정과 모델도 계속 쓸 수 있습니다. 새 위치로 옮기는 방법은 [개발 문서(영어)](docs/development.md#older-locations)에 있습니다.

## Special Thanks

airsub가 내 컴퓨터에서 실시간으로 음성을 받아쓸 수 있는 건 [tinyasr](https://github.com/dkaraush/tinyasr) 덕분입니다. 음성 인식 엔진과 모델을 공개해 주신 [Dmytro Karaush](https://github.com/dkaraush) 님과 기여자 여러분께 감사드립니다.

말소리가 있는 구간을 찾아주는 [Silero VAD](https://github.com/snakers4/silero-vad)를 개발한 Silero Team에도 감사드립니다.

## 라이선스

[GPL-3.0-or-later](LICENSE)로 배포하며 어떠한 보증도 제공하지 않습니다. 수익을 내는 방송에도 쓸 수 있습니다. 모델과 외부 구성 요소의 출처는 [NOTICE.md](NOTICE.md)에, 재배포 방법은 [배포 안내(영어)](DISTRIBUTING.md)에 있습니다.
