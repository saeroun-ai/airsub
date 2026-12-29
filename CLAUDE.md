# airsub 작업 지침

`airsub`는 마이크 음성을 로컬에서 전사하고 선택적으로 번역해 화면 오버레이와 가상 카메라에 자막을 표시한다. Rust 2024와 Rust 1.89 이상을 사용한다. 웹뷰 없이 네이티브로 렌더링하며 입력 지연, 유휴 CPU와 메모리 사용량을 낮게 유지한다.

이 파일이 공통 지침의 원본이다. `AGENTS.md`는 이 파일을 가리키는 상대 심볼릭 링크로 유지한다.

## 변경할 코드 찾기

- `src/main.rs`에서 CLI, 설정 적용 순서, 작업 스레드의 시작과 종료를 확인한다. 사용자 문서는 한국어로, CLI 도움말과 진단 메시지는 기존 영어 표현에 맞춰 작성한다.
- `src/audio/`에서 cpal 입력을 16 kHz 모노 f32로 변환하고 `src/asr/`에서 tinyasr와 VAD를 실행한다. 오디오 콜백과 UI 스레드에서 추론, 네트워크 응답, 빈 큐 공간을 기다리지 않는다.
- `src/pipeline.rs`와 `src/events.rs`가 원문을 먼저 전달한다. `src/subtitle.rs`에서 `SegmentKey`의 `id`와 `rev`가 모두 일치할 때만 번역을 붙인다. 늦게 도착한 번역이 수정된 문장을 덮지 않게 한다.
- 번역은 기본적으로 꺼져 있다. 공급자를 추가할 때는 `src/translate/`의 `Translator`와 `translate::build`, 설정 검증, `tests/translation.rs`를 함께 확인한다. 번역 실패 시에도 원문은 계속 표시한다.
- `src/render/`에서 cosmic-text와 tiny-skia로 자막을 그린다. `src/overlay/`는 변경이나 표시 시간에 맞춰 갱신하고 클릭 투과와 포커스 유지를 보장한다. X11은 softbuffer의 알파 처리에 의존하므로 버전을 올리면 투명도를 확인한다.
- `src/position.rs`와 `src/editor/`는 화면과 카메라 위치를 따로 관리한다. 위치 저장 시 다른 TOML 값과 주석을 보존한다.

## 카메라

`--output screen|camera|both`는 출력 대상을, `--camera-device`는 입력을, `--camera-output`은 가상 카메라 방식을 고른다. 기본 출력은 화면이다.

`src/camera/`에서 가상 출력을 먼저 준비한 뒤 원본 카메라를 연다. AirSub 자신의 출력을 다시 입력으로 고르지 않는다. 캡처와 합성은 자막 인식을 기다리지 않고 최신 프레임을 사용한다.

| 플랫폼 | 확인할 사항 |
| --- | --- |
| [Linux](docs/camera-linux.md) | `auto`는 이름이 `AirSub Camera`인 v4l2loopback 장치를 찾는다. `pipewire`와 `v4l2+pipewire`는 명시적으로 선택한다. 동시 출력에서는 한 번 합성한 프레임을 공유한다. |
| [Windows](docs/camera-windows.md) | Windows 11은 Media Foundation, Windows 10은 DirectShow가 기본이다. `src/camera/windows/`와 `native/windows/`의 공유 메모리 형식과 접근 권한을 함께 검토한다. Windows 11 전용 API는 동적으로 읽어 Windows 10 실행을 유지한다. |
| [macOS](docs/camera-macos.md) | `src/camera/macos/`와 `native/macos/`의 CoreMediaIO 확장 간 데이터 형식을 맞춘다. 서명과 활성화는 실제 Mac에서 확인한다. |

## 설정과 데이터

- `src/paths.rs`가 관리하는 기본 경로는 `~/.airsub`이며 Windows에서는 `%USERPROFILE%\.airsub`이다. 설정은 `config.toml`, 모델은 `models/asr/`와 `models/vad/`에 둔다.
- 설정을 변경하면 `src/config.rs`, `config.example.toml`, [README](README.md), 관련 CLI 테스트를 함께 확인한다. 테스트에는 임시 설정과 합성 입력을 우선 사용한다.
- `airsub models download`로만 모델을 내려받는다. tinyasr 버전을 바꿀 때는 `src/models.rs`의 `saeroun-ai/tinyasr` 고정 커밋, 파일 크기와 해시를 함께 검증한다.
- API 키는 환경 변수에서 읽는다. 사용자 지정 주소로 공식 서비스 키를 자동 전달하지 않는다. 원문, 번역문, 키를 로그나 오류 메시지에 남기지 않는다.

## 검증

저장소 루트에서 실행한다. Linux 빌드에는 ALSA 개발 패키지와 pkg-config가 필요하다.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

루트와 두 네이티브 구성 요소는 각각 독립된 Cargo 패키지다. 변경한 구성 요소의 테스트를 별도로 실행하고 세 패키지의 `Cargo.lock`을 버전 관리한다.

```sh
cargo test --locked --manifest-path native/windows/Cargo.toml --target-dir target
cargo test --locked --manifest-path native/macos/Cargo.toml --target-dir target
python3 -B -m unittest discover -s native/macos
```

- 마이크와 모델 없이 화면을 확인하려면 `cargo run --locked --release -- --demo --output screen --exit-after 10`을 쓴다. 카메라는 출력이 준비된 환경에서 `--demo --output camera --camera-device test`로 확인한다.
- 카메라 변경은 수신 앱에서 장치 목록, 실제로 바뀌는 프레임, 종료 후 장치 상태를 확인한다. 크로스 컴파일과 실제 OS에서의 실행 결과를 구분해 기록한다.
- Wine을 쓸 때는 임시 `HOME`, `XDG_DATA_HOME`, `WINEPREFIX`를 함께 격리하고 데스크톱 연동을 끈다. `WINEPREFIX`만 바꾸면 기존 파일 연결이 바뀔 수 있다.

## 배포

라이선스는 `GPL-3.0-or-later`다. [배포 안내](DISTRIBUTING.md)에 따라 `scripts/package-release.py`로 바이너리와 대응 소스를 함께 만든다. 새 빌드 입력이 소스 압축 파일에 포함되는지, 모델과 개인 설정이 제외되는지, 오프라인 빌드와 라이선스 고지가 유효한지 확인한다.
