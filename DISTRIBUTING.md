# 배포 안내

airsub 실행 파일에는 tinyasr가 정적으로 링크되므로 전체를 GPL-3.0-or-later로 배포합니다. 가상 카메라 “AirSub Camera”도 같은 라이선스를 따릅니다. 이 문서는 GPLv3 제6조 (d)항에 따라 실행 파일과 소스 코드를 온라인에 함께 올리는 절차입니다. 법률 자문이 아니며, 이 절차가 모든 라이선스 의무의 이행을 보장하지도 않습니다.

## 만들기

Python 3.11 이상과 README의 빌드 도구가 필요합니다. 크레이트를 내려받으므로 네트워크도 필요할 수 있습니다. 소스 압축 파일을 푼 폴더에서 실행하면 들어 있는 `vendor/`를 그대로 쓰므로 네트워크 없이 다시 만들 수 있습니다.

```sh
python3 scripts/package-release.py                      # 현재 운영체제용
python3 scripts/package-release.py \
  --target x86_64-unknown-linux-gnu \
  --target x86_64-pc-windows-gnu                        # 여러 대상을 한 번에
```

다른 대상용으로 빌드하려면 해당 Rust 타깃과 링커를 미리 설치해야 합니다. 결과는 `target/packages/airsub-<버전>/`에 생깁니다. 같은 폴더가 이미 있으면 덮어쓰지 않고 멈춥니다.

| 파일 | 내용 | 게시 |
| --- | --- | --- |
| `airsub-<버전>-source.tar.gz` | 앱과 카메라 소스, 모든 의존성 소스(`vendor/`), 설치 스크립트, 오프라인 빌드 설정 | 필수 |
| `airsub-<버전>-<대상>.tar.gz` 또는 `.zip` | 위 소스로 빌드한 실행 파일, 사용 문서(`docs/`), 라이선스와 고지, 소스 안내(`SOURCE.txt`) | 필수 |
| `SHA256SUMS` | 압축 파일의 체크섬 | 권장 |
| `REVIEW.txt` | 사람이 확인할 항목. 없으면 생기지 않습니다. | 안 함 |

스크립트는 로컬 파일만 만듭니다. 업로드, 태그, 릴리스 등록은 하지 않습니다. `cargo clean`은 `target/packages/`도 지우므로 게시한 파일은 다른 곳에 보관하세요.

Linux용 실행 파일은 빌드한 배포판보다 오래된 glibc에서 실행되지 않을 수 있습니다. 지원하려는 가장 오래된 배포판에서 빌드하세요.

### 운영체제별 카메라 구성

| 운영체제 | 실행 파일 묶음에 들어가는 것 | 소스 |
| --- | --- | --- |
| Windows | `camera/` 폴더의 `airsub_camera.dll`(Windows 11용 Media Foundation 소스와 DirectShow 필터)과 PowerShell 설치·제거 스크립트 | `native/windows/` |
| macOS | 없음. 카메라 확장은 서명해야 동작하므로 사용자가 직접 빌드하고 서명합니다. | `native/macos/` |
| Linux | 별도 파일 없음. 카메라 기능이 `airsub`에 들어 있습니다. 커널 모듈 v4l2loopback은 넣지 않으며, 사용자가 배포판 패키지로 설치합니다. | `src/camera/` |

사용법은 [Windows](docs/camera-windows.md), [macOS](docs/camera-macos.md), [Linux](docs/camera-linux.md) 문서에 있습니다.

- DLL은 실행 파일과 같은 대상으로 빌드합니다. `x86_64` 묶음에는 64비트 DLL만 들어가며, 32비트 프로그램은 64비트 DLL을 불러올 수 없습니다.
- 스크립트는 서명하거나 카메라를 설치·등록하지 않습니다.
- `native/windows`와 `native/macos`는 각각 `Cargo.lock`이 있는 별도 크레이트입니다. `vendor/`에는 세 `Cargo.lock`의 의존성이 모두 들어가며, 빠진 것이 있으면 소스 압축 파일을 만들기 전에 멈춥니다.
- 스크립트의 `SOURCES`와 `OPTIONAL_SOURCES`에 있는 파일만 넣습니다. `docs/`나 `native/` 등에 목록에 없는 파일이 있으면 멈춥니다. 빌드와 실행 중에 생기는 `native/*/target/`과 `__pycache__/`는 건너뜁니다.
- 인증서, 개인 키, 프로비저닝 프로파일은 저장소 폴더 밖에 두세요. macOS 서명 정보는 `native/macos/build_app.py`의 옵션으로만 넘기고 소스에 적지 마세요. 소스에 들어가는 서명 관련 파일은 팀 정보가 없는 `native/macos/airsub.entitlements`뿐입니다.

## 게시하기 전에

- [ ] `REVIEW.txt`의 항목을 모두 확인했습니다. 라이선스 파일이 빠진 크레이트는 [`LICENSES/supplemental.txt`](LICENSES/supplemental.txt)에 해당 버전의 고지가 있는지 봅니다. 없으면 원 저장소에서 찾아 보충하고 다시 만듭니다. `[source]`로 시작하는 항목은 `vendor/` 전체에서 찾은 것으로, 고지가 소스 압축 파일 어디에도 없다는 뜻입니다.
- [ ] `windows-gnu` 대상이면 [`LICENSES/mingw-w64.txt`](LICENSES/mingw-w64.txt)와 [`LICENSES/GCC-RUNTIME-EXCEPTION.txt`](LICENSES/GCC-RUNTIME-EXCEPTION.txt)가 빌드에 쓴 도구에 맞는지 확인했습니다.
- [ ] `THIRD-PARTY-NOTICES.txt`를 `Cargo.lock` 세 개(앱, `native/windows`, `native/macos`)의 변경분과 대조했습니다. 의존성은 버전마다 달라지므로 릴리스할 때마다 확인합니다. 자동 수집은 누락될 수 있고, 라이선스끼리 호환되는지는 검사하지 않습니다.
- [ ] 다른 사람의 코드를 수정했다면 수정한 사실과 날짜를 `NOTICE.md`에 적었습니다. airsub를 고쳐 재배포하는 사람도 수정 사실과 날짜를 눈에 띄게 표시해야 합니다.
- [ ] 저작권 표시, 라이선스 전문, 보증 부인 문구, 제3자 고지를 지우거나 바꾸지 않았습니다.
- [ ] 소스 압축 파일을 새 폴더에 풀어 `cargo build --frozen --release`로 빌드해 보았습니다.
- [ ] Windows 대상이면 같은 폴더에서 `cargo build --frozen --release --manifest-path native/windows/Cargo.toml`도 실행해 보았습니다.
- [ ] Windows 묶음을 새 폴더에 풀어 카메라의 설치, 표시, 제거를 실제 Windows 10과 11에서 확인했습니다.

## 게시하기

1. 실행 파일과 소스 압축 파일을 **같은 다운로드 페이지에 나란히** 올립니다. 소스는 실행 파일과 같은 방법으로, 추가 비용 없이 받을 수 있어야 합니다. 로그인이나 신청 절차를 소스에만 붙이지 않습니다.
2. 파일 이름을 바꾸지 않습니다. `SOURCE.txt`가 소스 파일의 이름과 체크섬을 가리킵니다. 다른 컴퓨터에서 따로 만든 결과는 소스 파일의 체크섬이 다르므로 섞지 말고 묶음별로 올립니다.
3. 소스를 다른 서버에 둔다면 실행 파일 바로 옆에 받는 위치를 분명히 안내합니다. 그 서버를 남이 운영하더라도 소스를 제공할 책임은 배포자에게 있습니다.
4. 실행 파일을 제공하는 동안에는 대응하는 소스도 계속 받을 수 있게 둡니다. 소스를 내릴 때는 실행 파일도 함께 내립니다.
5. GPL이 허용한 권리를 제한하는 조건(재배포 금지, 상업적 이용 금지, 별도 이용 약관 등)을 덧붙이지 않습니다.

GitHub가 자동으로 만드는 "Source code" 압축 파일에는 `vendor/`가 없습니다. 위에서 만든 소스 압축 파일을 따로 올리세요.

## 서명한 macOS 카메라를 배포한다면

이 스크립트로는 만들지 않습니다. 직접 서명한 앱을 다른 사람에게 배포하면 그 앱에도 GPL이 적용됩니다. 대응하는 소스 압축 파일을 함께 올리고 `LICENSE`, `NOTICE.md`, `LICENSES/`, `THIRD-PARTY-NOTICES.txt`를 앱과 같이 제공하세요. macOS 대상의 `THIRD-PARTY-NOTICES.txt`에는 `native/macos`의 의존성 고지도 들어 있습니다. 인증서와 개인 키는 공개하지 않습니다.

## 모델

모델은 어느 압축 파일에도 넣지 않습니다. 사용자가 `airsub models download ko`처럼 명령을 실행하면 [saeroun-ai/tinyasr의 고정 커밋](https://github.com/saeroun-ai/tinyasr/tree/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models)에서 인식 모델과 Silero VAD를 받습니다.

모델을 직접 배포하려면 인식 모델에는 GPL-3.0-or-later 조건을 지키고, Silero VAD에는 [MIT 고지](LICENSES/Silero-VAD-MIT.txt)를 함께 제공하세요. 학습 데이터의 라이선스는 별도로 확인해야 합니다.
