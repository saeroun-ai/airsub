# Windows 가상 카메라

airsub의 가상 카메라는 `airsub_camera.dll` 하나입니다. 관리자 권한으로 한 번 설치하면 브라우저, 화상 회의 앱, OBS에서 **AirSub Camera**를 고를 수 있습니다. 브라우저 설정을 바꾸거나 OBS, ffmpeg, 다른 가상 카메라를 설치할 필요는 없습니다.

DLL에는 두 가지 방식이 들어 있고, Windows 버전에 맞는 것을 씁니다.

| | Windows 11 | Windows 10 |
| --- | --- | --- |
| 방식 | Media Foundation 가상 카메라 | DirectShow 필터 |
| `camera.output` | `auto` 또는 `mf` | `auto` 또는 `directshow` |
| 카메라 목록에 보이는 때 | airsub가 카메라로 내보내는 동안만 | 항상. airsub가 꺼져 있으면 검은 화면 |
| 보이는 이름 | `AirSub Camera`와 Windows가 붙이는 말 | `AirSub Camera` |

> **확인한 범위.** x64용 Windows 11(빌드 26100)과 Windows 10(빌드 19045)에 `install.ps1`로 설치하고, `airsub --demo --output camera`가 보내는 640×480, 30fps 시험 영상을 시험 프로그램으로 받았습니다.
>
> - **Windows 11, Media Foundation.** 카메라 목록(`MFEnumDeviceSources`)에 이름이 `AirSub Camera`로 시작하는 장치가 하나 나왔습니다. NV12 영상을 1,471ms 동안 45장 받았고 45장 모두 내용이 바뀌었습니다. DirectShow에서도 같은 장치 하나만 보였고, 움직이는 YUY2 영상이 나왔습니다. airsub를 끝내자 두 목록에서 모두 사라졌습니다.
> - **Windows 10, DirectShow.** 카메라 목록에 `AirSub Camera`가 하나 나왔고, 640×480 영상을 NV12, YUY2, RGB32로 받아 각각 움직이는 것을 확인했습니다. airsub를 끝낸 뒤에도 목록에 남았습니다.
> - **Edge 159.** 임시 프로필에서 카메라 권한만 미리 허용하고 웹페이지의 `getUserMedia`로 확인했습니다. Windows 11의 Media Foundation 장치에서는 2.1초 동안 59장, Windows 10과 11의 DirectShow 필터에서는 각각 64장을 받았습니다. 세 경우 모두 640×480 영상이 계속 바뀌었습니다.
> - **설치와 제거.** 두 PC에서 PowerShell 5.1로 `-Dll` 없이 설치했습니다. DLL과 같은 폴더에서 실행할 때와 다른 폴더에서 실행할 때 모두 통과했습니다. Windows 11에서는 `-DirectShow` 추가 설치도 확인했습니다. `uninstall.ps1` 실행 후 두 PC 모두 등록 정보와 DLL이 제거됐습니다.
> - **아직 확인하지 않은 것.** 실제 웹캠 입력, Windows용 Chrome과 Firefox, OBS와 화상 회의 앱은 [확인할 항목](#실제-windows에서-확인할-항목)에 남아 있습니다.

## 필요한 것

- x64용 Windows 10 또는 11. Media Foundation 방식에는 Windows 11(빌드 22000 이상)이 필요합니다. ARM용 Windows는 확인하지 않았습니다.
- 설치하고 지울 때만 관리자 권한. airsub는 일반 사용자로 실행합니다.
- Windows N 에디션에서는 Windows 설정의 선택적 기능에서 **미디어 기능 팩**을 설치합니다. 화면 오버레이만 쓸 때는 필요 없습니다.

## 설치하고 지우기

`airsub_camera.dll`, `install.ps1`, `uninstall.ps1`이 한 폴더에 있어야 합니다. Windows 배포 압축 파일에서는 `camera` 폴더에 있습니다. 배포 파일이 없다면 먼저 [빌드](#빌드하기)합니다. **관리자 권한으로 연** PowerShell에서 그 폴더로 이동해 실행합니다.

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

`-ExecutionPolicy Bypass`는 이 명령에만 적용됩니다. 직접 빌드한 스크립트처럼 인터넷에서 받았다는 표시가 없는 파일은 `Bypass` 대신 더 엄격한 `RemoteSigned`로도 실행할 수 있습니다. 스크립트를 열어 내용을 먼저 확인해도 좋습니다. 하는 일은 두 가지입니다.

1. DLL을 `C:\Program Files\AirSub Camera`에 복사합니다. 관리자만 바꿀 수 있는 위치입니다.
2. `regsvr32`로 등록합니다. Windows 11에서는 Media Foundation 방식만, Windows 10에서는 DirectShow 필터만 등록합니다. 등록은 이 컴퓨터의 모든 사용자에게 적용됩니다.

새 버전으로 바꿀 때도 같은 명령을 씁니다. Windows 11에서 이전 버전의 DirectShow 필터를 쓰고 있었다면 이때 등록을 풉니다. 같은 이름의 검은 카메라가 하나 더 보이지 않게 하기 위해서입니다.

파일을 바꿀 수 없다고 나오면 airsub와 카메라를 쓰는 프로그램을 모두 닫고 다시 실행하세요. Windows 11에서는 Windows의 카메라 서비스가 DLL을 잠시 더 붙잡고 있을 수 있습니다. 그래도 안 되면 다시 시작한 뒤 설치합니다.

지울 때는 등록을 모두 풀고 복사한 파일을 지웁니다.

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```

airsub는 스스로 설치하거나 등록하지 않고, 관리자 권한도 요청하지 않습니다. 설치하지 않고 카메라 출력을 켜면 실제 카메라를 열기 전에 오류로 알려 줍니다.

## 사용하기

```powershell
airsub --demo --output camera    # 실제 카메라 없이 시험 화면으로 확인
airsub --list-cameras            # 실제 카메라의 이름
airsub --output camera           # 카메라 영상에 자막을 입혀 내보내기
```

OBS의 **비디오 캡처 장치**나 브라우저, 화상 회의의 카메라 설정에서 **AirSub Camera**를 고릅니다. Windows 11에서는 **airsub를 먼저 실행**해야 목록에 나타납니다. 이미 열려 있던 프로그램이 새 카메라를 찾지 못하면 그 프로그램을 다시 시작하거나 페이지를 새로 고칩니다.

- **권한.** Windows 11은 **설정 > 개인 정보 및 보안 > 카메라**, Windows 10은 **설정 > 개인 정보 > 카메라**에서 데스크톱 앱의 카메라 사용을 허용해야 합니다. Windows 11에서는 시험 화면만 내보낼 때도 필요할 수 있습니다.
- **출력.** `camera.output`이나 `--camera-output`에 적습니다. `"AirSub Camera"`라고 적어도 `"auto"`와 같습니다. `mf`나 `directshow`를 직접 적으면 그 방식만 쓰고, 안 되면 다른 방식으로 바꾸지 않고 오류로 끝납니다.
- **카메라 고르기.** `default`는 첫 번째 실제 카메라입니다. 다른 프로그램이 만든 가상 카메라는 이름으로 지정할 때만 씁니다. 지정한 카메라가 없거나 이름이 여러 개와 맞으면 다른 카메라로 바꾸지 않고 오류를 냅니다. 이름이 같은 카메라가 여럿이면 `--list-cameras`가 ID를 앞에 보여 줍니다. AirSub Camera 자신은 입력으로 고를 수 없습니다.
- **입력 방식.** Media Foundation으로 읽습니다. DirectShow만 지원하는 오래된 캡처 카드와 가상 카메라는 목록에 나오지 않습니다.
- **크기.** 화면 비율이 다르면 자르지 않고 검은 여백을 넣습니다. 다른 프로그램은 `[camera]`에 적은 크기와 1280×720, 1920×1080, 640×480, 640×360 중에서 고를 수 있고, 크기가 다르면 DLL이 바꿉니다. 너비가 4의 배수가 아닌 크기는 목록에 나오지 않습니다.
- **airsub를 끝낼 때.** Windows 11에서는 카메라가 목록에서 사라지므로, 보고 있던 프로그램에서 카메라 연결이 끊깁니다. DirectShow 필터는 목록에 남고 검은 화면으로 바뀝니다. 어느 쪽도 마지막 영상을 멈춘 채로 보여 주지 않습니다.
- **여러 프로그램.** 동시에 여러 프로그램이 볼 수 있습니다. airsub는 하나만 카메라로 내보낼 수 있고, 두 번째는 오류를 내고 끝납니다.

### Windows 11에서 DirectShow 필터도 쓰기

Windows 11은 Media Foundation 가상 카메라를 DirectShow 프로그램에도 보여 주므로 보통은 필터가 필요 없습니다. 오래된 프로그램이 카메라를 찾지 못할 때만 추가로 설치합니다.

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -DirectShow
airsub --output camera --camera-output directshow
```

필터는 `directshow`를 직접 적어야 영상을 받습니다. 그러지 않으면 목록에 검은 화면만 나오는 AirSub Camera가 하나 더 보입니다. `-DirectShow` 없이 `install.ps1`을 다시 실행하면 필터만 빠집니다.

## 빌드하기

Windows에서는 Rust와 MSVC 빌드 도구(또는 MinGW-w64)가 필요합니다.

```powershell
powershell -ExecutionPolicy Bypass -File native\windows\build.ps1
```

결과는 설치 스크립트와 함께 `target\camera-windows\package`에 생깁니다. 이 스크립트는 아무것도 설치하지 않습니다.

32비트 프로그램에서 DirectShow 필터를 쓰려면 `-With32Bit`를 붙입니다. MSVC 빌드 도구와 `rustup target add i686-pc-windows-msvc`가 필요하고, `airsub_camera32.dll`이 함께 생깁니다. `install.ps1`은 DirectShow 필터를 설치할 때 이 파일이 옆에 있으면 같이 설치합니다. 32비트 빌드는 아직 해 보지 않았습니다.

Linux에서는 다음과 같이 빌드하고 두 스크립트와 함께 Windows로 옮깁니다.

```sh
cargo build --release --locked --target x86_64-pc-windows-gnu \
  --manifest-path native/windows/Cargo.toml --target-dir target/camera-windows
# 결과: target/camera-windows/x86_64-pc-windows-gnu/release/airsub_camera.dll
```

DLL에는 코드 서명이 없습니다. 스마트 앱 컨트롤이나 회사 정책이 서명 없는 DLL을 막을 수 있습니다. 배포한다면 서명을 권합니다. DLL도 GPL-3.0-or-later이므로 [배포 안내](../DISTRIBUTING.md)에 따라 `native/windows/Cargo.lock`의 의존성까지 포함한 소스와 제3자 고지를 함께 제공해야 합니다.

## 문제 해결

| 증상 | 확인할 것 |
| --- | --- |
| `is not installed` | `install.ps1`을 관리자 권한으로 실행합니다. Windows 11에서 `directshow`를 적었다면 `-DirectShow`를 붙입니다. |
| `only the DirectShow camera is installed` | Windows 11에 이전 버전의 필터만 있습니다. `install.ps1`을 다시 실행하면 브라우저에서도 보이는 방식으로 바뀝니다. |
| `needs Windows 11` | Windows 10에서는 `camera.output`을 `auto`나 `directshow`로 둡니다. |
| `Windows cannot load "AirSub Camera"` | 새 `install.ps1`로 다시 설치합니다. 스마트 앱 컨트롤이나 백신이 DLL을 막았는지도 봅니다. |
| `Windows cannot start the virtual camera` | airsub와 DLL의 버전이 같은지 보고 다시 설치합니다. 그래도 안 되면 뒤에 나오는 오류 코드와 함께 알려 주세요. |
| `another airsub already provides` | 다른 airsub를 끝냅니다. |
| `Windows does not let airsub use the camera`, `Windows does not let airsub provide` | Windows 설정에서 데스크톱 앱의 카메라 사용을 허용합니다. |
| `the camera is busy` | 같은 카메라를 쓰는 프로그램을 닫습니다. |
| `Media Foundation is missing` | N 에디션이면 미디어 기능 팩을 설치합니다. |
| Windows 11에서 목록에 안 보임 | airsub가 `--output camera`로 실행 중인지 봅니다. 그다음 그 프로그램을 다시 시작합니다. |
| Windows 10에서 목록에 안 보임 | 그 프로그램을 다시 시작합니다. 32비트이거나 Media Foundation만 쓰는 프로그램이면 필터가 보이지 않습니다. |
| 카메라는 있지만 검은 화면만 나옴 | airsub와 그 프로그램을 같은 Windows 사용자로 실행했는지 봅니다. airsub와 DLL의 버전이 다르면 다시 설치합니다. Windows 11에서 AirSub Camera가 둘이면 다른 하나를 고릅니다. |

## 구조

```text
                                                  ┌─ 파이프로 약속한 공유 메모리 ─▶ Windows 카메라 서비스(MF 소스) ─▶ 브라우저, 앱, OBS
실제 카메라 ─ Media Foundation ─▶ airsub: 자막 합성 ─┤
                                                  └─ 같은 세션의 공유 메모리 ─▶ 필터(프로그램 안) ─ DirectShow ─▶ 화면
```

한 번에 한쪽만 씁니다.

- **지연.** 카메라에서는 최신 영상 한 장만 보관하고, 늦어지면 오래된 영상을 버립니다. 새 영상은 이벤트로 알리므로 받는 쪽이 일정 간격으로 확인하며 기다리지 않습니다.
- **공유 메모리.** 영상 세 장을 돌려 씁니다. 읽는 쪽이 멈추거나 느려도 airsub는 기다리지 않습니다. 복사하는 동안 영상이 바뀌면 알아채고 버립니다. 받는 쪽은 메모리에 적힌 크기와 버전을 믿지 않고 실제 크기와 비교합니다.
- **멈춤.** 드라이버가 응답하지 않아도 airsub는 2초까지만 기다립니다. 카메라가 처음 15초 또는 실행 중 5초 동안 영상을 보내지 않으면 오류를 냅니다.
- **색.** Media Foundation 방식은 NV12와 YUY2, 필터는 여기에 RGB32까지 내보냅니다. NV12와 YUY2는 BT.601 제한 범위입니다. OBS에서 색이 다르면 장치 속성의 색 공간을 601, 범위를 제한으로 맞춥니다.

### 접근 범위

- **DirectShow.** 같은 Windows 세션에서 같은 사용자로 실행한 프로그램만 공유 메모리를 열 수 있습니다.
- **Media Foundation.** 소스는 프로그램 안이 아니라 Windows 카메라 서비스(세션 0, Local Service 계정)에서 돌아갑니다. airsub는 현재 사용자에게만 보이는 카메라를 만들고, 실행할 때마다 새로 정한 이름의 파이프를 엽니다. 이 파이프에는 그 사용자와 Windows의 서비스 계정(Local Service, SYSTEM)만 연결할 수 있고 원격 연결은 받지 않습니다. 소스는 파이프의 주인과 Windows 세션이 airsub가 알려 준 것과 같은지 확인한 다음에만 영상을 받으므로, 함께 로그인한 다른 사용자의 airsub와 섞이지 않습니다.
- 같은 사용자로 실행한 악성 프로그램이나 Local Service로 실행되는 다른 서비스까지 막지는 못합니다.

| 위치 | 내용 |
| --- | --- |
| `src/camera/windows.rs`, `src/camera/windows/` | 카메라 입력, 방식 고르기, 가상 카메라의 시작과 끝, 영상 보내기 |
| `native/windows/src/mf.rs`, `native/windows/src/mf/` | Media Foundation 소스 |
| `native/windows/src/bridge_client.rs` | 카메라 서비스에서 airsub의 영상 받기 |
| `native/windows/src/`의 나머지 | DirectShow 필터와 등록 |
| `native/windows/*.ps1` | 빌드, 설치, 제거 |

`src/camera/windows/`의 `protocol.rs`, `bridge.rs`, `fit.rs`, `pacer.rs`는 DLL에도 들어갑니다. `protocol.rs`나 `bridge.rs`에서 약속을 바꾸면 버전을 올리고 둘 다 다시 빌드해야 합니다. MF 소스에 필요한 함수와 Windows 11에만 있는 함수는 실행 중에 찾으므로 Windows 10과 N 에디션에서도 airsub와 필터를 불러올 수 있습니다.

## 개발

Windows가 없어도 다음을 확인할 수 있습니다. 공유 메모리의 구조, 크기 조절, 색 변환, 프레임 수 조절, 카메라와 출력 고르기를 시험합니다.

```sh
cargo test --manifest-path native/windows/Cargo.toml --target-dir target/camera-windows
cargo clippy --all-targets --manifest-path native/windows/Cargo.toml \
  --target-dir target/camera-windows --target x86_64-pc-windows-gnu
```

같은 `cargo test`를 Windows에서 실행하면 airsub가 쓴 영상이 필터와 MF 소스를 거쳐 받는 쪽까지 가는 과정도 시험합니다. 카메라, 설치, 관리자 권한은 필요 없고 실행 중인 airsub를 방해하지 않습니다. 다만 Windows 카메라 서비스가 소스를 불러오는 부분은 설치한 뒤에만 확인할 수 있습니다.

### 실제 Windows에서 확인할 항목

- [ ] `native/windows`와 airsub의 테스트가 모두 통과합니다.
- [x] Windows 10과 11에서 `install.ps1`과 `uninstall.ps1`로 설치하고 제거합니다.
- [ ] `build.ps1`로 빌드하고 DLL을 쓰는 중에 업데이트하면 안내가 나오는지 확인합니다.
- [ ] Windows 11에서 `airsub --demo --output camera`를 실행하면 Chrome, Edge, Firefox, Windows 카메라 앱, 화상 회의 앱, OBS에 AirSub Camera가 하나만 보이고, 영상이 똑바로, 맞는 색으로 나옵니다.
- [ ] Windows 10에서 `airsub.exe`와 필터가 문제없이 뜨고, OBS와 브라우저에서 보입니다.
- [ ] 1920×1080과 너비가 4의 배수가 아닌 크기, 60프레임도 나옵니다.
- [ ] 여러 USB 카메라와 캡처 카드의 영상 방향, 색, 프레임 수가 맞습니다.
- [ ] 두 프로그램이 동시에 보고, 하나를 닫아도 다른 쪽은 계속됩니다.
- [ ] airsub를 끝내거나 강제로 종료하면 Windows 11에서는 카메라가 사라지고 필터는 검은 화면으로 바뀝니다. 다시 실행하면 돌아옵니다. (끝낸 뒤 Windows 11 목록에서 사라지고 Windows 10 목록에 남는 것만 확인)
- [ ] 두 사용자가 함께 로그인해 각자 airsub를 켜도 자기 영상만 보입니다.
- [ ] 실행 중에 실제 카메라를 뽑으면 오류가 나옵니다. `Ctrl+C`로 바로 끝나고 카메라 표시등이 꺼집니다.
- [ ] 관리자 권한 OBS와 일반 airsub, 또는 그 반대로도 작동합니다.
- [ ] 필요하면 32비트 필터를 빌드해 32비트 프로그램에서 확인합니다.
- [ ] CPU 사용량과 지연이 적당합니다.
