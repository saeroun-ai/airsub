# macOS 가상 카메라

macOS에서 다른 앱에 카메라로 보이려면 **카메라 확장 프로그램**(CoreMediaIO Camera Extension)이 필요합니다. airsub의 확장 프로그램은 `AirSub Camera.app` 안에 들어 있고, 사용자가 직접 켜야 작동합니다. OBS나 ffmpeg는 필요 없습니다.

> **확인 상태.** 이 기능은 Linux에서 `aarch64-apple-darwin`용 타입 검사와 단위 테스트까지만 마쳤습니다. 실제 Mac에서 링크, 서명, 활성화, 영상 전달을 확인하기 전에는 배포하지 마세요. [확인할 항목](#실제-mac에서-확인할-항목)을 아래에 정리했습니다.

## 필요한 것

- macOS 12.3 이상
- 서명된 `AirSub Camera.app`

macOS는 서명하지 않은 확장 프로그램을 켜 주지 않습니다. 앱을 직접 빌드한다면 유료 Apple Developer Program 계정이 있어야 합니다. 화면 오버레이만 쓸 때는 이 앱이 필요 없습니다.

## 설치하고 켜기

1. `AirSub Camera.app`을 `/Applications`(응용 프로그램) 폴더로 옮깁니다. 다른 위치에서는 켜지지 않습니다.
2. 앱을 열고 **Activate**를 누릅니다. 터미널에서는 다음과 같이 실행합니다.

   ```sh
   "/Applications/AirSub Camera.app/Contents/MacOS/airsub-camera" activate
   ```

3. 시스템 설정에서 승인합니다.
   - macOS 15 이상: **일반 > 로그인 항목 및 확장 프로그램 > 카메라 확장 프로그램**
   - 이전 버전: **개인정보 보호 및 보안**에서 "AirSub Camera" 차단 안내 옆의 **허용**
4. 이미 열려 있던 OBS나 화상 회의 앱은 다시 시작합니다.

지금 상태는 `airsub-camera status`로 볼 수 있습니다. 앱은 묻지 않고 확장 프로그램을 켜거나 끄지 않습니다.

## 사용하기

```sh
airsub --demo --output camera    # 실제 카메라 없이 시험 화면으로 확인
airsub --list-cameras            # 카메라의 ID와 이름
airsub --output camera           # 카메라 영상에 자막을 입혀 내보내기
```

OBS의 비디오 캡처 장치나 화상 회의의 카메라 설정에서 **AirSub Camera**를 고릅니다.

- **권한.** 처음 실행하면 카메라 권한을 묻습니다. 터미널에서 실행했다면 터미널 앱에 권한을 줍니다. macOS가 가상 카메라도 카메라로 다루므로 시험 화면만 쓸 때도 권한이 필요합니다. 거부했다면 **시스템 설정 > 개인정보 보호 및 보안 > 카메라**에서 바꾸고 airsub를 다시 시작하세요.
- **카메라 고르기.** `default`는 시스템의 기본 카메라입니다. 기본 카메라가 가상 카메라이면 첫 번째 실제 카메라를 씁니다. 이름이나 ID로 지정한 카메라가 없으면 다른 카메라로 바꾸지 않고 오류를 냅니다. AirSub Camera 자신은 입력으로 고를 수 없습니다.
- **크기.** 화면 비율이 다르면 자르지 않고 검은 여백을 넣습니다. 다른 앱이 고를 수 있는 크기는 1280×720, 1920×1080, 960×540, 640×480, 640×360입니다. `[camera]`의 크기와 다르면 확장 프로그램이 크기를 바꿉니다. 1920×1080보다 큰 설정은 줄어들고, 세로 화면에는 좌우 여백이 생깁니다.
- **airsub가 꺼져 있을 때.** 카메라 목록에는 계속 보이고, 어두운 단색 화면이 나옵니다. 마지막 영상을 멈춘 채로 보여 주지 않습니다.

## 끄고 지우기

앱을 지우기 전에 먼저 끕니다. 앱에서 **Deactivate**를 누르거나 다음을 실행합니다.

```sh
"/Applications/AirSub Camera.app/Contents/MacOS/airsub-camera" deactivate
```

재시동이 필요하다고 나오면 재시동한 다음 앱을 지웁니다.

## 직접 빌드하고 서명하기

Mac, Rust, Python 3.11 이상, Xcode 명령줄 도구가 필요합니다. `stapler` 같은 공증 도구를 찾지 못하면 Xcode를 설치하세요.

### Apple Developer 사이트에서 준비하기

1. **App ID**를 등록하고 **System Extension** 기능을 켭니다. 기본 이름은 `io.github.saeroun-ai.airsub.camera`입니다. 다른 팀이 이미 등록한 이름은 쓸 수 없으므로, 필요하면 자신의 이름을 정해 `--bundle-id`로 넘깁니다. 확장 프로그램의 ID는 뒤에 `.extension`이 붙습니다.
2. 인증서를 준비합니다. 배포하려면 **Developer ID Application**, 등록한 Mac에서만 시험하려면 **Apple Development** 인증서를 씁니다.
3. 이 App ID와 인증서로 **프로비저닝 프로파일**을 만들어 내려받습니다.

### 빌드와 서명

```sh
security find-identity -v -p codesigning    # 인증서 이름 확인

python3 native/macos/build_app.py \
  --team ABCDE12345 \
  --identity "Developer ID Application: 이름 (ABCDE12345)" \
  --profile ~/Downloads/AirSub_Camera.provisionprofile
```

결과는 `target/macos-camera/AirSub Camera.app`입니다. 스크립트는 프로파일이 팀, App ID, System Extension 기능과 맞는지 먼저 확인합니다. 확장 프로그램과 앱을 차례로 서명하지만 설치, 활성화, 공증은 하지 않습니다.

| 옵션 | 용도 |
| --- | --- |
| `--unsigned` | 서명 없이 빌드만 확인합니다. macOS는 이 앱의 확장 프로그램을 켜 주지 않습니다. |
| `--target` | Apple Silicon과 Intel을 함께 지원하려면 `aarch64-apple-darwin`과 `x86_64-apple-darwin`을 각각 지정합니다. |
| `--build 2` | 빌드 번호입니다. 같은 버전을 다시 설치할 때는 번호를 올려야 확장 프로그램이 교체됩니다. |

### 공증

Developer ID로 서명한 앱은 배포하기 전에 공증을 받습니다. `airsub-notary`는 `xcrun notarytool store-credentials`로 키체인에 저장해 둔 이름입니다.

```sh
cd target/macos-camera
ditto -c -k --keepParent "AirSub Camera.app" AirSub-Camera.zip
xcrun notarytool submit AirSub-Camera.zip --keychain-profile airsub-notary --wait
xcrun stapler staple "AirSub Camera.app"
```

`staple`까지 끝난 앱을 다시 압축해 배포합니다. 이 앱도 GPL-3.0-or-later이므로 [배포 안내](../DISTRIBUTING.md)에 따라 `native/macos/Cargo.lock`의 의존성까지 포함한 소스와 제3자 고지를 함께 제공해야 합니다.

### airsub 실행 파일 서명

`airsub` 자체에는 System Extension 권한이나 프로파일이 필요 없습니다. 공증을 위해 hardened runtime으로 서명한다면 마이크와 카메라 권한을 넣어야 합니다.

```sh
codesign --force --timestamp --options runtime \
  --entitlements native/macos/airsub.entitlements \
  --sign "Developer ID Application: 이름 (ABCDE12345)" target/release/airsub
```

airsub를 별도의 `.app`으로 묶는다면 그 앱의 `Info.plist`에 `NSCameraUsageDescription`과 `NSMicrophoneUsageDescription`도 필요합니다. 없으면 macOS가 앱을 강제로 종료합니다.

## 문제 해결

| 증상 | 확인할 것 |
| --- | --- |
| `is not installed or not enabled` | `airsub-camera status`를 실행하고 시스템 설정에서 승인했는지 봅니다. |
| `move "AirSub Camera.app" to /Applications` | `/Applications`로 옮긴 앱을 실행합니다. |
| 앱이 열리자마자 종료됨 | 프로파일이 서명과 맞지 않을 때 생깁니다. App ID, 팀, 인증서를 확인합니다. |
| `the signature is not valid` | Developer ID로 서명했다면 공증했는지 확인합니다. |
| `does not take pictures` | 다른 airsub가 실행 중인지, 카메라 권한이 있는지 확인합니다. |
| 다른 앱에 카메라가 안 보임 | 그 앱을 다시 시작합니다. |
| 새 버전이 적용되지 않음 | `--build` 번호를 올려 다시 빌드하고 **Activate**를 누릅니다. |

확장 프로그램의 상태와 기록은 다음 명령으로 봅니다.

```sh
systemextensionsctl list
log show --last 10m --predicate 'process == "airsub-camera-extension"'
```

## 구조

```text
실제 카메라 ─ AVFoundation ─▶ airsub: 자막 합성 ─ CMIO 큐 ─▶ 싱크 ─ 확장 프로그램 ─ 소스 ─▶ OBS, 화상 회의
```

- airsub는 완성한 영상을 확장 프로그램의 싱크 스트림에 넣고, 확장 프로그램은 이를 소스 스트림으로 넘깁니다. 영상은 IOSurface로 전달하므로 크기가 같으면 확장 프로그램이 픽셀을 복사하지 않습니다.
- 대기 중인 영상은 하나를 넘지 않습니다. 늦어지면 새 영상을 그리기 전에 건너뜁니다.
- 아무도 AirSub Camera를 보지 않으면 확장 프로그램이 영상을 초당 10장 이하로 받고, airsub도 그만큼만 합성합니다. airsub도 꺼져 있으면 아무 작업도 하지 않습니다.
- 확장 프로그램은 샌드박스에서 실행되며 카메라, 네트워크, 파일 권한이 없습니다.
- 한 번에 한 프로그램만 영상을 넣을 수 있습니다. 다만 보내는 쪽이 airsub인지는 확인하지 않습니다. 카메라 권한이 있는 다른 프로그램도 airsub가 꺼져 있을 때 영상을 넣을 수 있습니다.

| 위치 | 내용 |
| --- | --- |
| `src/camera/macos.rs`, `src/camera/macos/` | 카메라 입력과 싱크로 보내기 |
| `native/macos/src/extension/` | 카메라 확장 프로그램 |
| `native/macos/src/setup/` | 확장 프로그램을 켜고 끄는 앱 |
| `native/macos/build_app.py` | 번들, `Info.plist`, 권한, 서명 |

`src/camera/macos/shared.rs`와 `buffers.rs`는 airsub와 확장 프로그램이 함께 씁니다. 카메라 ID처럼 양쪽이 맞아야 하는 값을 바꾸면 둘 다 다시 빌드해야 합니다.

## 개발

Mac이 없어도 다음을 확인할 수 있습니다. 카메라를 열거나 확장 프로그램을 설치하지 않습니다.

```sh
cargo test --manifest-path native/macos/Cargo.toml --target-dir target/macos-camera
cargo clippy --manifest-path native/macos/Cargo.toml --target-dir target/macos-camera --target aarch64-apple-darwin
python3 -B -m unittest discover -s native/macos
```

### 실제 Mac에서 확인할 항목

- [ ] `build_app.py`로 빌드, 서명, 공증이 됩니다.
- [ ] Activate, 승인, `status`, 새 버전으로 교체, Deactivate가 됩니다.
- [ ] `airsub --demo --output camera`의 영상이 OBS와 화상 회의 앱에 나옵니다.
- [ ] 1280×720이 아닌 크기(1920×1080, 세로 화면)도 나옵니다.
- [ ] 내장 카메라, USB 카메라, iPhone 카메라의 영상, 색, 프레임 수가 맞습니다.
- [ ] 영상을 받는 앱보다 airsub를 먼저 켜도, 나중에 켜도 작동합니다.
- [ ] airsub를 끝내거나 강제로 종료하면 어두운 화면으로 바뀌고, 다시 실행하면 영상이 돌아옵니다.
- [ ] 실행 중에 카메라를 뽑으면 오류가 나옵니다. 잠자기에서 깨어난 뒤에도 작동합니다.
- [ ] 아무도 보지 않을 때와 보고 있을 때의 CPU 사용량과 지연이 적당합니다.
