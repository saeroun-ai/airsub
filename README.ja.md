<h1 align="center">
  <img src="assets/airsub.svg" width="112" height="112" alt=""><br>
  airsub
</h1>

<p align="center">
  <a href="README.md">한국어</a> · <strong>日本語</strong> · <a href="README.en.md">English</a>
</p>

airsubは、マイクに向かって話した内容をリアルタイムで字幕にするアプリです。画面に字幕を重ねたり、字幕入りのカメラ映像をOBSやビデオ会議で使ったりできます。音声認識はお使いのPCで行います。翻訳は必要に応じて有効にできます。

## インストールとプレビュー

[リリースページ](https://github.com/saeroun-ai/airsub/releases)からお使いのOS用のアーカイブをダウンロードして展開します。該当するファイルがない場合は、[ソースからビルドする手順（英語）](docs/development.md#build-from-source)を参照してください。

展開したフォルダーでターミナルを開き、デモを実行します。マイク、カメラ、音声認識モデルがなくても字幕の表示を確認できます。終了するにはターミナルで`Ctrl+C`を押します。

| OS | デモの実行 | 以下のコマンドで`airsub`の代わりに入力する名前 |
| --- | --- | --- |
| Linux, macOS | `./airsub --demo` | `./airsub` |
| Windows PowerShell | `.\airsub.exe --demo` | `.\airsub.exe` |

## 自分の声を字幕にする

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

## よく使うコマンド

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

## OBSやビデオ会議で使う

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

## 翻訳とプライバシー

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

## 困ったときは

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

## Special Thanks

airsubがお使いのPCでリアルタイムに文字起こしできるのは、[tinyasr](https://github.com/dkaraush/tinyasr)のおかげです。音声認識エンジンとモデルを公開してくださった[Dmytro Karaush](https://github.com/dkaraush)さんと開発に携わった皆さんに感謝します。

人が話している区間を検出する[Silero VAD](https://github.com/snakers4/silero-vad)を開発したSilero Teamにも感謝します。

## ライセンス

[GPL-3.0-or-later](LICENSE)で配布しており、いかなる保証もありません。収益化した配信でも使えます。モデルや外部コンポーネントの出典は[NOTICE.md（韓国語）](NOTICE.md)、再配布の方法は[配布ガイド（英語）](DISTRIBUTING.md)を参照してください。
