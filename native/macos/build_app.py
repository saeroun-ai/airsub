#!/usr/bin/env python3
"""Build "AirSub Camera.app", which contains the camera extension of airsub. See docs/camera-macos.md.

    python3 native/macos/build_app.py --team TEAMID --identity NAME --profile FILE
    python3 native/macos/build_app.py --unsigned

Only writes to the output folder (target/macos-camera by default). It installs and activates nothing,
and does not contact Apple except for the timestamp of the signature. Needs macOS, cargo and the
Xcode command line tools. An unsigned app shows whether everything builds; macOS does not activate it.
"""

import argparse
import os
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
APP = "AirSub Camera"
BUNDLE_ID = "io.github.saeroun-ai.airsub.camera"
PROGRAM, EXTENSION = "airsub-camera", "airsub-camera-extension"
ICON = "airsub.icns"
# Sink streams, which airsub sends its pictures to, came with this version.
MINIMUM_MACOS = "12.3"
INSTALL = "com.apple.developer.system-extension.install"


def fail(message):
    raise SystemExit(f"error: {message}")


def run(*command, **options):
    print("+", *command, file=sys.stderr, flush=True)
    return subprocess.run([str(part) for part in command], check=True, **options)


class Names:
    """The identifiers that have to fit together. src/setup/request.rs relies on `extension`."""

    def __init__(self, bundle_id, team):
        if not re.fullmatch(r"[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+", bundle_id):
            fail(f"not a bundle identifier: {bundle_id}")
        if not re.fullmatch(r"[A-Z0-9]{10}", team):
            fail(f"not a team ID (10 capital letters and digits): {team}")
        self.app = bundle_id
        self.extension = f"{bundle_id}.extension"
        self.team = team
        self.group = f"{team}.{bundle_id}"
        # macOS only accepts a name that starts with an app group of the extension.
        self.service = f"{self.group}.extension"


def common_info(version, build):
    return {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleShortVersionString": version,
        "CFBundleSupportedPlatforms": ["MacOSX"],
        # Activating again replaces the extension only if one of the two versions is another one.
        "CFBundleVersion": build,
        "LSMinimumSystemVersion": MINIMUM_MACOS,
        "NSHumanReadableCopyright": "Copyright (c) 2026 airsub contributors. GPL-3.0-or-later.",
    }


def app_info(names, version, build):
    return common_info(version, build) | {
        "CFBundleDisplayName": APP,
        "CFBundleExecutable": PROGRAM,
        "CFBundleIconFile": ICON,
        "CFBundleIdentifier": names.app,
        "CFBundleName": APP,
        "CFBundlePackageType": "APPL",
        "LSApplicationCategoryType": "public.app-category.video",
        "NSHighResolutionCapable": True,
    }


def extension_info(names, version, build):
    return common_info(version, build) | {
        "CFBundleDisplayName": APP,
        "CFBundleExecutable": EXTENSION,
        "CFBundleIdentifier": names.extension,
        "CFBundleName": APP,
        "CFBundlePackageType": "SYSX",
        "CMIOExtension": {"CMIOExtensionMachServiceName": names.service},
        "NSSystemExtensionUsageDescription": (
            "Offers the picture of your camera with the subtitles of airsub to OBS and video meetings."
        ),
    }


def app_entitlements(names):
    return {
        INSTALL: True,
        # The provisioning profile is matched against these two.
        "com.apple.application-identifier": f"{names.team}.{names.app}",
        "com.apple.developer.team-identifier": names.team,
    }


def extension_entitlements(names):
    """No camera, network or files: the pictures come through CoreMediaIO."""
    return {
        "com.apple.security.app-sandbox": True,
        "com.apple.security.application-groups": [names.group],
    }


def check_profile(profile, names):
    """What Apple's profile has to allow. Without it, macOS kills the app when it starts."""
    allowed = profile.get("Entitlements", {})
    if names.team not in profile.get("TeamIdentifier", []):
        fail(f"the provisioning profile is not from the team {names.team}")
    pattern = allowed.get("com.apple.application-identifier", "")
    identifier = f"{names.team}.{names.app}"
    if pattern != identifier and not (pattern.endswith("*") and identifier.startswith(pattern[:-1])):
        fail(f"the provisioning profile is for {pattern or 'no app'}, not for {identifier}")
    if allowed.get(INSTALL) is not True:
        fail(f"the provisioning profile does not allow {INSTALL}: add the System Extension capability")


def write_plist(path, content):
    with path.open("xb") as file:
        plistlib.dump(content, file)


def assemble(app, binaries, names, version, build, profile=None):
    """Creates the unsigned bundle `app` and returns the path of the extension in it."""
    contents = app / "Contents"
    # macOS looks for this name.
    extension = contents / "Library" / "SystemExtensions" / f"{names.extension}.systemextension"
    for folder, info, program in (
        (contents, app_info(names, version, build), PROGRAM),
        (extension / "Contents", extension_info(names, version, build), EXTENSION),
    ):
        (folder / "MacOS").mkdir(parents=True)
        write_plist(folder / "Info.plist", info)
        shutil.copy(binaries / program, folder / "MacOS" / program)
    resources = contents / "Resources"
    resources.mkdir()
    for name in ("LICENSE", "NOTICE.md"):
        shutil.copy(ROOT / name, resources / name)
    shutil.copy(ROOT / "assets" / ICON, resources / ICON)
    if profile:
        shutil.copyfile(profile, contents / "embedded.provisionprofile")
    return extension


def compile_binaries(targets, target_dir, out):
    env = os.environ | {"MACOSX_DEPLOYMENT_TARGET": MINIMUM_MACOS}
    for target in targets:
        run(
            "cargo", "build", "--release", "--locked", "--manifest-path", HERE / "Cargo.toml",
            "--target", target, "--target-dir", target_dir, env=env,
        )  # fmt: skip
    for program in (PROGRAM, EXTENSION):
        built = [target_dir / target / "release" / program for target in targets]
        if len(built) == 1:
            shutil.copy(built[0], out / program)
        else:
            run("lipo", "-create", *built, "-output", out / program)


def sign(path, entitlements, identity, work):
    file = work / f"{path.name}.entitlements"
    write_plist(file, entitlements)
    run(
        "codesign", "--force", "--timestamp", "--options", "runtime",
        "--entitlements", file, "--sign", identity, path,
    )  # fmt: skip


def parse(args):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--team", help="your 10-character Apple team ID")
    parser.add_argument("--identity", help="name of the certificate in your keychain, see `security find-identity`")
    parser.add_argument("--profile", type=Path, help="provisioning profile of the app (.provisionprofile)")
    parser.add_argument("--unsigned", action="store_true", help="only build; macOS will not activate the result")
    parser.add_argument("--bundle-id", default=BUNDLE_ID, help=f"App ID registered for your team [{BUNDLE_ID}]")
    parser.add_argument("--build", help="CFBundleVersion, higher than the last one [the version]")
    parser.add_argument("--target", action="append", help="Rust target; twice for a universal app [this Mac]")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "macos-camera", help="folder for the app")
    options = parser.parse_args(args)
    given = [options.team, options.identity, options.profile]
    if options.unsigned and any(given):
        parser.error("--unsigned does not go with --team, --identity and --profile")
    if not options.unsigned and not all(given):
        parser.error("signing needs --team, --identity and --profile; or use --unsigned")
    if options.build and not re.fullmatch(r"\d+(\.\d+){0,2}", options.build):
        parser.error("--build must look like 7 or 1.2.3")
    for target in options.target or []:
        if target not in ("aarch64-apple-darwin", "x86_64-apple-darwin"):
            parser.error(f"not a macOS target: {target}")
    return options


def main():
    options = parse(sys.argv[1:])
    if platform.system() != "Darwin":
        fail("this needs a Mac")
    names = Names(options.bundle_id, options.team or "UNSIGNED00")
    if options.profile:
        decoded = run("security", "cms", "-D", "-i", options.profile, stdout=subprocess.PIPE).stdout
        check_profile(plistlib.loads(decoded), names)
    version = tomllib.loads((HERE / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    host = "aarch64" if platform.machine() == "arm64" else "x86_64"
    targets = list(dict.fromkeys(options.target or [f"{host}-apple-darwin"]))

    options.out.mkdir(parents=True, exist_ok=True)
    final = options.out / f"{APP}.app"
    if final.exists():
        fail(f"{final} already exists; move it away first")
    # A failed run leaves no half-finished app.
    with tempfile.TemporaryDirectory(prefix="work-", dir=options.out) as temporary:
        work = Path(temporary)
        compile_binaries(targets, ROOT / "target" / "macos-camera", work)
        app = work / final.name
        extension = assemble(app, work, names, version, options.build or version, options.profile)
        if not options.unsigned:
            # From the inside out: the signature of the app covers the extension.
            sign(extension, extension_entitlements(names), options.identity, work)
            sign(app, app_entitlements(names), options.identity, work)
            run("codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
        app.rename(final)

    print(f"\n{final}")
    if options.unsigned:
        print("Not signed: macOS will not activate it.")
    else:
        print("Signed, but not notarized or installed. See docs/camera-macos.md for the next steps.")


if __name__ == "__main__":
    try:
        main()
    except (subprocess.CalledProcessError, OSError) as error:
        fail(error)
