<h1 align="center">
  <img src="assets/airsub.svg" width="112" height="112" alt=""><br>
  airsub
</h1>

<p align="center">
  <a href="#한국어">한국어</a> · <a href="#日本語">日本語</a> · <a href="#english">English</a>
</p>

## 한국어

airsub는 마이크로 들어오는 말을 실시간 자막으로 보여 줍니다. 자막을 화면에 띄우거나 웹캠 영상에 넣어 OBS와 화상 회의에서 쓸 수 있습니다. 음성 인식은 내 컴퓨터에서 처리하며 번역은 선택 사항입니다.

### 설치하고 자막 미리 보기

[릴리스 페이지](https://github.com/saeroun-ai/airsub/releases)에서 운영체제에 맞는 압축 파일을 받아 풉니다. 해당 파일이 없으면 [소스에서 빌드하는 방법(영어)](docs/development.md#build-from-source)을 참고하세요.

압축을 푼 폴더에서 터미널을 열고 데모를 실행해 보세요. 마이크나 카메라, 음성 인식 모델이 없어도 예시 자막이 나옵니다. 종료하려면 터미널에서 `Ctrl+C`를 누르세요.

| 운영체제 | 데모 실행 | 아래 명령에서 `airsub` 대신 입력할 이름 |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

### 내 목소리로 자막 띄우기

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

### 자주 쓰는 명령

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

### OBS와 화상 회의에서 쓰기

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

### 번역과 개인정보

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

### 문제 해결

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

### 라이선스

[GPL-3.0-or-later](LICENSE)로 배포하며 어떠한 보증도 제공하지 않습니다. 수익을 내는 방송에도 쓸 수 있습니다. 모델과 외부 구성 요소의 출처는 [NOTICE.md](NOTICE.md)에, 재배포 방법은 [배포 안내(영어)](DISTRIBUTING.md)에 있습니다.

## 日本語

airsubは、マイクに向かって話した内容をリアルタイムで字幕にするアプリです。画面に字幕を重ねたり、字幕入りのカメラ映像をOBSやビデオ会議で使ったりできます。音声認識はお使いのPCで行います。翻訳は必要に応じて有効にできます。

### インストールとプレビュー

[リリースページ](https://github.com/saeroun-ai/airsub/releases)からお使いのOS用のアーカイブをダウンロードして展開します。該当するファイルがない場合は、[ソースからビルドする手順（英語）](docs/development.md#build-from-source)を参照してください。

展開したフォルダーでターミナルを開き、デモを実行します。マイク、カメラ、音声認識モデルがなくても字幕の表示を確認できます。終了するにはターミナルで`Ctrl+C`を押します。

| OS | デモの実行 | 以下のコマンドで`airsub`の代わりに入力する名前 |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

### 自分の声を字幕にする

話す言語に合うモデルを一度だけダウンロードします。初期設定は韓国語です。**日本語で話す場合**は`airsub models download ja`を実行し、下の例に従って設定を変更してください。

| 話す言語 | モデルのダウンロード | `model` | `languages` |
| --- | --- | --- | --- |
| 韓国語 | `airsub models download ko` | `"ko.tzf"` | `["ko"]` |
| 日本語 | `airsub models download ja` | `"ja.tzf"` | `["ja"]` |
| 英語 | `airsub models download en` | `"en-es-it-pt.tzf"` | `["en"]` |

モデルをダウンロードしても認識言語は自動で切り替わりません。韓国語以外を使う場合は、初回起動時に作成される設定ファイルの`[asr]`で上の2項目を変更します。英語のモデルはスペイン語（`es`）、イタリア語（`it`）、ポルトガル語（`pt`）にも対応しています。

- Linux、macOSでは`~/.airsub/config.toml`を開きます。
- Windowsでは`%USERPROFILE%\.airsub\config.toml`を開きます。

日本語の設定例です。同じ項目を追加するとエラーになるので、既存の値を書き換えてください。

```toml
[asr]
model = "ja.tzf"
languages = ["ja"]
```

設定を保存したら、ターミナルで`airsub`を実行して話してみてください。設定を変更したときは再起動が必要です。画面の上部に字幕が表示されます。字幕に重なった部分をクリックしても、その下のウィンドウを操作できます。

### よく使うコマンド

| 操作 | コマンド |
| --- | --- |
| 画面だけに表示する（既定） | `airsub --output screen` |
| 仮想カメラだけに出力する | `airsub --output camera` |
| 画面とカメラの両方に表示する | `airsub --output both` |
| マイクを一覧から選ぶ | `airsub --list-devices` → `airsub --audio-device "名前"` |
| カメラを一覧から選ぶ | `airsub --list-cameras` → `airsub --output camera --camera-device "名前"` |
| 2台目のモニターに表示する | `airsub --monitor 1` |
| 画面の字幕位置を変える | `airsub position screen` |
| カメラの字幕位置を変える | `airsub position camera` |

画面とカメラの字幕位置は個別に保存できます。プレビューで字幕をドラッグするか、矢印キーで動かします。`Enter`で保存、`Esc`でキャンセルします。airsubの実行中に保存すると、次の字幕から反映されます。

文字の大きさや色は`[style]`で変更できます。カメラの字幕の大きさだけを調整するには、`[camera]`の`text_scale`を変更します。全項目は[config.example.toml](config.example.toml)（コメントは韓国語）で確認できます。

### OBSやビデオ会議で使う

画面に字幕を表示するだけなら、この手順は不要です。字幕入りの映像をほかのアプリに送るには、先に仮想カメラを準備します。

| 環境 | 初回の準備 |
| --- | --- |
| [Windows 10・11](docs/camera-windows.md#install-and-uninstall) | PowerShellを管理者として開き、展開先の`camera`フォルダーで`powershell -ExecutionPolicy Bypass -File .\install.ps1`を一度実行します。通常の起動に管理者権限は不要です。 |
| [Linux・Chromeなど](docs/camera-linux.md#set-up-v4l2loopback) | v4l2loopbackをインストールし、`exclusive_caps=1`を指定して`AirSub Camera`という名前のデバイスを作成します。 |
| [Linux・Fedoraのカメラアプリなど](docs/camera-linux.md#pipewire-output) | PipeWireを使うアプリでは追加のモジュールは不要です。下の起動コマンドに`--camera-output pipewire`を追加します。 |
| [macOS](docs/camera-macos.md#install-and-activate) | 別途署名したカメラ拡張機能をインストールし、システム設定で有効にします。拡張機能は配布ファイルに含まれておらず、Macの実機ではまだ検証していません。 |

1. 先に`airsub --output camera`を実行します。Webカメラなしで試すには`airsub --demo --output camera`を使います。
2. OBSや会議アプリのカメラ一覧で **AirSub Camera** を選びます。実際のWebカメラはairsubが使用します。

LinuxでChromeとFedoraのカメラアプリを同時に使うときは、上記のv4l2loopbackの設定を済ませ、`airsub --output camera --camera-output v4l2+pipewire`で起動してください。

### 翻訳とプライバシー

初期設定では翻訳は無効です。原文はすぐに表示され、翻訳が終わるとその下に訳文が表示されます。自分のPCで英語に翻訳するには、Ollamaで`gemma3:4b`をダウンロードし、設定ファイルの`[translate]`を変更します。

```toml
[translate]
provider = "ollama"
model = "gemma3:4b"
target = "en"
```

| `provider` | 必要なもの | 認識した文の送信先 |
| --- | --- | --- |
| `ollama` | `model` | 自分のPCのOllama（既定のアドレス） |
| `deepl` | 環境変数`DEEPL_API_KEY` | DeepL |
| `openai` | `model`、環境変数`OPENAI_API_KEY` | OpenAI |

`target`は翻訳先の言語です。翻訳を無効にするには`provider = "none"`に戻します。APIキーは設定ファイルに保存しないでください。DeepLの場合は、airsubを起動するターミナルで次のように環境変数を設定します。

- Linux, macOS — `export DEEPL_API_KEY="your-key"`
- Windows PowerShell — `$env:DEEPL_API_KEY = "your-key"`

マイクの音声が外部に送信されることはありません。翻訳が無効なら、ネットワークを使うのはモデルのダウンロード時だけです。DeepLまたはOpenAIを有効にすると、認識した文がそのサービスに送信されます。

### 困ったときは

| 症状 | 確認すること |
| --- | --- |
| 他のアプリでカメラが使用中と表示される | 実際のカメラはairsubが使っています。そのアプリでは**AirSub Camera**を選んでください。 |
| airsubがカメラを開けない | 実際のカメラを使っている他のアプリを閉じ、OSの設定でカメラの使用が許可されているか確認してください。 |
| 一覧にAirSub Cameraがない | 初回の準備が済んでいるか確認します。先にairsubを起動してから、アプリを再起動するかページを再読み込みしてください。 |
| 話しても字幕が出ない | `airsub models list`と`airsub --list-devices`でモデルとマイクを確認します。macOSではターミナルアプリにマイクの許可が必要です。 |
| ゲームの上に字幕が出ない | Windowsの排他的フルスクリーンの上には表示できません。ゲームをボーダーレスウィンドウに切り替えてください。 |
| OBSのウィンドウキャプチャやゲームキャプチャに字幕が映らない | 画面の字幕は独立したウィンドウです。画面キャプチャまたはAirSub Cameraを使ってください。 |
| Linuxで日本語や韓国語が正しく表示されない | Noto Sans CJKフォントをインストールしてください。 |
| LinuxのX11で背景が透明にならない | picomなどのコンポジターを有効にしてください。 |
| CPU使用率が高い | `[asr]`で`low_cpu = true`、`beam = 1`に変更し、`languages`を1言語に絞ってください。 |

以前のバージョンの設定とモデルも引き続き使えます。新しい場所に移す方法は[開発者向けドキュメント（英語）](docs/development.md#older-locations)にあります。

### ライセンス

[GPL-3.0-or-later](LICENSE)で配布しており、いかなる保証もありません。収益化した配信でも使えます。モデルや外部コンポーネントの出典は[NOTICE.md（韓国語）](NOTICE.md)、再配布の方法は[配布ガイド（英語）](DISTRIBUTING.md)を参照してください。

## English

airsub turns speech from your microphone into live subtitles. Display them on your screen or add them to your webcam video for OBS and video calls. Speech recognition runs on your computer. Translation is optional.

### Install and preview subtitles

Download and extract the archive for your system from the [releases page](https://github.com/saeroun-ai/airsub/releases). If there’s no matching archive, follow the [build instructions](docs/development.md#build-from-source).

Open a terminal in the extracted folder and try the demo. It shows sample subtitles without a microphone, camera or speech model. Press `Ctrl+C` in the terminal to quit.

| System | Run the demo | Use this in place of `airsub` below |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

### Caption your voice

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

### Common tasks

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

### Use subtitles in OBS and video calls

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

### Translation and privacy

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

### Troubleshooting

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

### License

airsub is licensed under [GPL-3.0-or-later](LICENSE) and comes with no warranty. You may use it for monetized streams. See [NOTICE.md](NOTICE.md) (in Korean) for the origin of the models and third-party components, and the [distribution guide](DISTRIBUTING.md) if you want to redistribute it.
