# airsub

Copyright (c) 2026 airsub contributors

airsub는 자유 소프트웨어입니다. 자유 소프트웨어 재단이 공표한 GNU 일반 공중 사용 허가서 제3판 또는 그 이후 판(GPL-3.0-or-later)에 따라 사용, 수정, 재배포할 수 있습니다. 상품성이나 특정 목적에 대한 적합성을 포함해 어떠한 보증도 제공하지 않습니다. 자세한 조건은 함께 제공한 [GNU GPL 제3판 전문](LICENSE)을 참조하세요.

- 2026-12-29에 airsub의 라이선스 표기를 GPL-3.0-or-later로 통일하고 설정 경로와 모델 설치 방식을 변경했습니다.
- 2026-12-29에 AirSub Camera, 입력과 출력 선택, 화면과 카메라의 자막 위치 편집 기능을 추가했습니다.
- 공식 실행 파일의 [대응 소스](DISTRIBUTING.md)는 같은 릴리스에서 추가 비용 없이 받을 수 있도록 함께 배포합니다. 빌드 방법은 대응 소스에 포함된 `docs/development.md`에 있습니다.

## 음성 인식과 모델

- 실행 파일에는 [tinyasr 0.1.0](https://crates.io/crates/tinyasr/0.1.0)이 포함됩니다. 해당 버전의 소스와 저작권 고지를 대응 소스의 `vendor`에 보존합니다. tinyasr와 ASR 모델에는 [GPL-3.0-or-later](LICENSE)가 적용됩니다.
- 모델은 실행 파일에 포함하지 않습니다. 사용자가 다운로드를 요청하면 [saeroun-ai/tinyasr의 고정 버전](https://github.com/saeroun-ai/tinyasr/tree/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models)에서 압축 파일을 받습니다. [원본 저장소의 안내](https://github.com/saeroun-ai/tinyasr/blob/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/README.md#license)와 [tinyasr 저작권자가 부여한 앱 스토어 추가 허가](LICENSES/tinyasr-EXCEPTION.md)를 참조하세요. 이 추가 허가는 airsub 전체에 부여한 허가가 아닙니다.
- tinyasr 제작자는 모델 학습에 주로 ESPnet의 [YODAS v3](https://huggingface.co/datasets/espnet/yodas3)([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/))를 사용했다고 밝힙니다. 개별 출처는 데이터셋 카드에 있습니다. 우즈베크어 모델은 [kotib.ai](https://kotib.ai/)와 협력해 학습했습니다.
- 음성 활동 감지 모델 [Silero VAD](https://github.com/snakers4/silero-vad)는 Silero Team의 [MIT 라이선스](LICENSES/Silero-VAD-MIT.txt)를 따릅니다. 해당 파일을 재배포할 때는 저작권 고지와 허가문을 함께 제공하세요.

## 그 밖의 구성 요소

각 의존성의 저작권과 라이선스는 해당 권리자에게 있습니다. 배포본의 제3자 고지와 [보충 고지](LICENSES/supplemental.txt), 대응 소스의 각 패키지에 포함된 고지를 함께 참조하세요.

Windows GNU 빌드에는 [MinGW-w64 런타임 고지](LICENSES/mingw-w64.txt)와 libgcc에 대한 [GCC 런타임 라이브러리 예외](LICENSES/GCC-RUNTIME-EXCEPTION.txt)가 함께 제공됩니다. 이 예외는 해당 런타임 코드에 적용됩니다.
