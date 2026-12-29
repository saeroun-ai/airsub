# Distribution guide

tinyasr is statically linked into the airsub executable, so the whole program is distributed under GPL-3.0-or-later. The virtual camera, "AirSub Camera", is under the same license. This guide describes how to publish the executables and their source code together online under section 6(d) of the GPLv3. It is not legal advice, and following it does not guarantee that every license obligation is met.

## Building the archives

You need Python 3.11 or later and the build tools listed in the [development guide](docs/development.md). You may also need network access, because crates are downloaded. If you run the script in an unpacked source archive, it uses the included `vendor/` directory and can rebuild everything offline.

```sh
python3 scripts/package-release.py                      # for the current operating system
python3 scripts/package-release.py \
  --target x86_64-unknown-linux-gnu \
  --target x86_64-pc-windows-gnu                        # several targets in one run
```

To build for another target, first install its Rust target and a linker for it. The results are written to `target/packages/airsub-<version>/`. If that directory already exists, the script stops instead of overwriting it.

| File | Contents | Publish |
| --- | --- | --- |
| `airsub-<version>-source.tar.gz` | App and camera source, user guides and logo, source for all dependencies (`vendor/`), installation scripts, offline build configuration | Required |
| `airsub-<version>-<target>.tar.gz` or `.zip` | Executable built from the source above, user guides in Korean (`README.md`), Japanese (`README.ja.md`) and English (`README.en.md`), the logo they show (`assets/airsub.svg`), English technical guides (`docs/`), on Linux a desktop entry (`assets/airsub.desktop`), licenses and notices, source information (`SOURCE.txt`) | Required |
| `SHA256SUMS` | Checksums of the archives | Recommended |
| `REVIEW.txt` | Items for a person to check. Not created if there are none. | No |

The script only creates local files. It does not upload anything, create tags or register releases. `cargo clean` also deletes `target/packages/`, so keep a copy of published files elsewhere.

A Linux executable may not run with a glibc older than the one on the distribution where it was built. Build on the oldest distribution you want to support.

### Camera components by operating system

| Operating system | Included in the binary archive | Source |
| --- | --- | --- |
| Windows | A `camera/` directory with `airsub_camera.dll` (the Media Foundation source for Windows 11 and the DirectShow filter) and the PowerShell scripts that install and remove it | `native/windows/` |
| macOS | Nothing. The camera extension only works when signed, so users build and sign it themselves. | `native/macos/` |
| Linux | No separate files. Camera support is built into `airsub`. The v4l2loopback kernel module is not included, and users install it from their distribution's packages. | `src/camera/` |

For usage, see the [Windows](docs/camera-windows.md), [macOS](docs/camera-macos.md) and [Linux](docs/camera-linux.md) guides.

- The DLL is built for the same target as the executable. An `x86_64` archive contains only the 64-bit DLL, which 32-bit programs cannot load.
- The script does not sign anything, and it does not install or register the camera.
- `native/windows` and `native/macos` are separate crates, each with its own `Cargo.lock`. `vendor/` contains the dependencies from all three `Cargo.lock` files. If any are missing, the script stops before creating the source archive.
- Only files listed in `SOURCES` and `OPTIONAL_SOURCES` in the script are included. The script stops if it finds an unlisted file in directories such as `assets/`, `docs/` or `native/`. It skips `native/*/target/` and `__pycache__/`, which are created by building and running the code.
- Keep certificates, private keys and provisioning profiles outside the repository directory. Pass macOS signing details only through the options of `native/macos/build_app.py`, and do not write them into the source. The only signing-related file in the source is `native/macos/airsub.entitlements`, which contains no team information.

## Before publishing

- [ ] I have checked every item in `REVIEW.txt`. For a crate without a license file, see whether [`LICENSES/supplemental.txt`](LICENSES/supplemental.txt) has the notice for that version. If it does not, find the notice in the upstream repository, add it and build the archives again. Items that start with `[source]` come from a search of all of `vendor/` and mean that the notice is nowhere in the source archive.
- [ ] For a `windows-gnu` target, I have checked that [`LICENSES/mingw-w64.txt`](LICENSES/mingw-w64.txt) and [`LICENSES/GCC-RUNTIME-EXCEPTION.txt`](LICENSES/GCC-RUNTIME-EXCEPTION.txt) match the tools used for the build.
- [ ] I have compared `THIRD-PARTY-NOTICES.txt` with the changes in all three `Cargo.lock` files (the app, `native/windows` and `native/macos`). Dependencies differ between versions, so check this for every release. Automatic collection can miss notices, and it does not check whether the licenses are compatible with each other.
- [ ] If I modified someone else's code, I have recorded that fact and the date in `NOTICE.md`. Anyone who modifies and redistributes airsub must also state prominently that they changed it and when.
- [ ] I have not removed or altered any copyright notices, license texts, warranty disclaimers or third-party notices.
- [ ] I have unpacked the source archive into a new directory and built it with `cargo build --frozen --release`.
- [ ] For a Windows target, I have also run `cargo build --frozen --release --manifest-path native/windows/Cargo.toml` in the same directory.
- [ ] I have unpacked the Windows archive into a new directory and confirmed on real Windows 10 and Windows 11 systems that the camera can be installed, appears and can be removed.

## Publishing

1. Put the binary and source archives **side by side on the same download page**. The source must be available in the same way as the executables and at no extra charge. Do not require a login or a request for the source alone.
2. Do not rename the files. `SOURCE.txt` refers to the source archive by name and checksum. Results built separately on another computer have a source archive with a different checksum, so do not mix them. Upload each set together.
3. If the source is hosted on another server, give clear directions to it right next to the executables. Even if someone else runs that server, the distributor remains responsible for providing the source.
4. Keep the corresponding source available for as long as you offer the executables. If you take down the source, take down the executables too.
5. Do not add conditions that restrict the rights granted by the GPL, such as a ban on redistribution or commercial use, or separate terms of use.

The "Source code" archives that GitHub generates automatically do not contain `vendor/`. Upload the source archive created above separately.

## Distributing a signed macOS camera

This script does not build one. If you distribute an app you signed yourself to other people, the GPL applies to that app too. Publish the corresponding source archive with it, and provide `LICENSE`, `NOTICE.md`, `LICENSES/` and `THIRD-PARTY-NOTICES.txt` along with the app. For macOS targets, `THIRD-PARTY-NOTICES.txt` also contains the notices for the dependencies of `native/macos`. Do not publish certificates or private keys.

## Models

No archive contains any models. When a user runs a command such as `airsub models download ko`, airsub downloads the recognition model and Silero VAD from a [pinned commit of saeroun-ai/tinyasr](https://github.com/saeroun-ai/tinyasr/tree/8bdecc4d2bdd3eb53f3c7961372f8b102ea86dd0/models).

If you distribute the models yourself, comply with GPL-3.0-or-later for the recognition models and include the [MIT notice](LICENSES/Silero-VAD-MIT.txt) with Silero VAD. The licensing of the training data must be checked separately.
