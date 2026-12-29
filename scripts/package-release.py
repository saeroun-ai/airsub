#!/usr/bin/env python3
"""Build a local airsub release: binary archives plus the corresponding source.

    python3 scripts/package-release.py [--target TRIPLE]...

Everything lands in target/packages/<name>-<version>/, which must not exist yet.
Nothing is published, signed or installed. See DISTRIBUTING.md for what to do with the result.
Needs Python 3.11+ and cargo. `cargo vendor` may download crates; in an unpacked source archive,
the dependencies in vendor/ are used instead, offline.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSE_ID = "GPL-3.0-or-later"

# The only files that are ever packaged. Any other file inside SOURCE_DIRS is an error, so that
# neither a needed file is dropped nor a private one shipped unnoticed.
SOURCE_DIRS = ("src", "tests", "scripts", "LICENSES", "assets", "docs", "native")
USER_GUIDES = ("README.md", "README.ja.md", "README.en.md")  # They link to each other, so ship all.
SOURCES = (  # Each has to match something.
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    *USER_GUIDES,
    "DISTRIBUTING.md",
    "config.example.toml",
    "LICENSE",
    "NOTICE.md",
    "LICENSES/GCC-RUNTIME-EXCEPTION.txt",
    "LICENSES/Silero-VAD-MIT.txt",
    "LICENSES/mingw-w64.txt",
    "LICENSES/supplemental.txt",
    "LICENSES/tinyasr-EXCEPTION.md",
    "assets/airsub.desktop",
    "assets/airsub.icns",
    "assets/airsub.ico",
    "assets/airsub.png",
    "assets/airsub.rc",
    "assets/airsub.svg",
    "docs/camera-linux.md",
    "docs/camera-macos.md",
    "docs/camera-windows.md",
    "docs/development.md",
    "native/macos/Cargo.toml",
    "native/macos/Cargo.lock",
    "native/macos/*.py",
    "native/macos/airsub.entitlements",  # Only this one: others could contain somebody's team ID.
    "native/macos/src/**/*.rs",
    "native/windows/Cargo.toml",
    "native/windows/Cargo.lock",
    "native/windows/*.ps1",
    "native/windows/src/**/*.rs",
    "scripts/*.py",
    "src/**/*.rs",
    "tests/**/*.rs",
)
OPTIONAL_SOURCES = (
    "docs/*.md",
    "native/*/README.md",
    "native/*/build.rs",
    "native/*/tests/**/*.rs",
    "native/windows/*.def",
)
# What cargo writes when somebody builds a native crate in place. Never packaged, like __pycache__.
BUILD_DIRS = ("native/macos/target", "native/windows/target")
BINARY_DOCS = (
    *USER_GUIDES,
    "assets/airsub.svg",  # Shown in the user guides.
    "config.example.toml",
    "LICENSE",
    "NOTICE.md",
    "DISTRIBUTING.md",
)
BINARY_DOC_DIRS = ("LICENSES", "docs")
# Belongs into the application menu of a Linux desktop, together with airsub.svg. See docs/development.md.
DESKTOP_ENTRY = "assets/airsub.desktop"

# The camera parts that other programs load are crates of their own, each with its own Cargo.lock.
APP = "Cargo.toml"
CAMERA_MACOS = "native/macos/Cargo.toml"  # Source only: whoever builds it has to sign it.
CAMERA_WINDOWS = "native/windows/Cargo.toml"
MANIFESTS = (APP, CAMERA_MACOS, CAMERA_WINDOWS)
CAMERA_DLL = "airsub_camera.dll"
# What `cargo vendor` prints. Anything else in .cargo/config.toml is personal and never packaged.
VENDOR_CONFIG = {
    "source": {
        "crates-io": {"replace-with": "vendored-sources"},
        "vendored-sources": {"directory": "vendor"},
    }
}

LEGAL_NAME = re.compile(r"licen[cs]e|copying|copyright|notice|patents|^authors", re.I)
# Matches such as copying.rs or usernotice.c are code, not notices.
CODE_SUFFIXES = set(".a .asm .c .cc .cpp .go .h .hpp .js .json .lib .o .pl .pm .py .rs .s .toml".split())
COPYRIGHT_LINE = re.compile(r"copyright\s*(\(c\)|©|\d{4})", re.I)
# MinGW libraries that are not part of Windows, so a program that needs them does not start elsewhere.
MINGW_DLL = re.compile(rb"lib(?:gcc_s|stdc\+\+|winpthread)[\w+-]*\.dll", re.I)


def fail(message):
    raise SystemExit(f"error: {message}")


def cargo(*args, cwd, env=None):
    print("+ cargo", *args, file=sys.stderr, flush=True)
    result = subprocess.run(
        ["cargo", *args], cwd=cwd, env=env, check=True, stdout=subprocess.PIPE, encoding="utf-8"
    )
    return result.stdout


def read_text(path):
    data = path.read_bytes()
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("latin-1")
    return text.replace("\r\n", "\n").strip("\n")


def vendored_sources():
    """The dependencies in an unpacked source archive; nothing in an ordinary checkout."""
    config, vendor = ROOT / ".cargo" / "config.toml", ROOT / "vendor"
    if not (config.is_file() and vendor.is_dir()):
        return set()
    if tomllib.loads(config.read_text(encoding="utf-8")) != VENDOR_CONFIG:
        fail(f"{config} has other settings than the source archive; move them to ~/.cargo/config.toml")
    files = {config}
    for checksums in vendor.glob("*/.cargo-checksum.json"):
        # Only what cargo put there, so that no other file is shipped unnoticed.
        listed = json.loads(checksums.read_text(encoding="utf-8"))["files"]
        files |= {checksums, *(checksums.parent / name for name in listed)}
    return files


def is_build_output(path):
    inside = path.relative_to(ROOT)
    return "__pycache__" in inside.parts or any(inside.is_relative_to(name) for name in BUILD_DIRS)


def collect_sources():
    files, missing = set(), []
    for pattern in SOURCES + OPTIONAL_SOURCES:
        matched = {path for path in ROOT.glob(pattern) if path.is_file() and not is_build_output(path)}
        if not matched and pattern in SOURCES:
            missing.append(pattern)
        files |= matched
    if missing:
        fail("nothing matches these; add the files or change SOURCES:\n  " + "\n  ".join(missing))

    present = files | {
        path for name in SOURCE_DIRS for path in (ROOT / name).rglob("*") if not is_build_output(path)
    }
    rejected = [
        str(path.relative_to(ROOT))
        for path in sorted(present)
        if path.is_symlink()
        or any(part.startswith(".") for part in path.relative_to(ROOT).parts)
        or (path not in files and not path.is_dir())
    ]
    if rejected:
        fail("unexpected files; remove them or extend SOURCES:\n  " + "\n  ".join(rejected))

    files |= vendored_sources()
    packaged = {path.relative_to(ROOT).parts[0] for path in files} | {".git", "target"}
    skipped = sorted(path.name for path in ROOT.iterdir() if path.name not in packaged)
    if skipped:
        print("not packaged (check that the build does not need them):", *skipped, file=sys.stderr)
    return sorted(files)


def make_tar(folder, archive):
    now = int(time.time())

    def clean(info):  # Drops the maintainer's user name and local permissions.
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        info.mtime = now
        info.mode = 0o755 if info.isdir() or info.mode & 0o100 else 0o644
        return info

    with tarfile.open(archive, "x:gz", compresslevel=6) as tar:
        tar.add(folder, arcname=folder.name, filter=clean)


def make_zip(folder, archive):
    with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as output:
        for path in sorted(folder.rglob("*")):
            if path.is_file():
                output.write(path, path.relative_to(folder.parent))


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def manifests_for(target):
    """The crates that people on this target use, whether as a binary or by building the source."""
    if "windows" in target:
        return (APP, CAMERA_WINDOWS)
    return (APP, CAMERA_MACOS) if "apple-darwin" in target else (APP,)


def metadata_of(stage, manifest, *args):
    return json.loads(
        cargo("metadata", "--frozen", "--format-version=1", "--manifest-path", manifest, *args, cwd=stage)
    )


def check_vendored(stage):
    """Every crate in every Cargo.lock has to come from vendor/, or an offline rebuild fails.

    Returns the crates, for any platform, whose license text is nowhere in the source archive.
    """
    vendor = (stage / "vendor").resolve()
    supplemental = set(re.split(r"[\s,]+", read_text(stage / "LICENSES/supplemental.txt")))
    review = {}
    for manifest in MANIFESTS:
        metadata = metadata_of(stage, manifest)
        for crate in metadata["packages"]:
            if crate["id"] == metadata["resolve"]["root"]:
                continue
            folder = Path(crate["manifest_path"]).resolve().parent
            label = f"{crate['name']}-{crate['version']}"
            if not folder.is_relative_to(vendor):
                fail(f"{manifest}: {label} is not in vendor/")
            if label not in supplemental and not ships_license(folder, crate["license_file"]):
                review[label] = f"{label}: ships no license file, and LICENSES/supplemental.txt does not name it"
    return [review[label] for label in sorted(review)]


def linked_crates(stage, manifest, target):
    """Normal and build dependencies for one target. May list a few crates that are not linked."""
    metadata = metadata_of(stage, manifest, f"--filter-platform={target}")
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    seen, queue = {root}, [root]
    while queue:
        for dep in nodes[queue.pop()]["deps"]:
            if dep["pkg"] not in seen and any(kind["kind"] != "dev" for kind in dep["dep_kinds"]):
                seen.add(dep["pkg"])
                queue.append(dep["pkg"])
    return [p for p in metadata["packages"] if p["id"] in seen - {root}]


def legal_files(folder, license_file):
    declared = (folder / license_file).resolve() if license_file else None
    for path in sorted(folder.rglob("*")):
        if not path.is_file():
            continue
        in_licenses = any(part.lower() == "licenses" for part in path.relative_to(folder).parts[:-1])
        named = LEGAL_NAME.search(path.name) and path.suffix.lower() not in CODE_SUFFIXES
        if named or in_licenses or path == declared:
            yield path


def ships_license(folder, license_file):
    return any(not path.name.lower().startswith("authors") for path in legal_files(folder, license_file))


def copyright_lines(folder):
    found = {}
    for path in sorted(folder.rglob("*")):
        if path.suffix.lower() in {".rs", ".md", ".txt", ".c", ".h"} and path.is_file():
            for line in read_text(path).splitlines():
                if COPYRIGHT_LINE.search(line):
                    found[line.strip(" \t/*#;")[:200]] = None
    return list(found)


def third_party_notices(stage, target):
    """Returns the notices text and the points that a person has to check."""
    index, incomplete, review = [], [], []
    texts = {}  # Identical texts are printed once, with every crate that ships them.
    manifests = manifests_for(target)
    crates = {(p["name"], p["version"]): p for m in manifests for p in linked_crates(stage, m, target)}
    for _, crate in sorted(crates.items()):
        label = f"{crate['name']} {crate['version']}"
        folder = Path(crate["manifest_path"]).resolve().parent
        spdx = crate["license"] or "NOT DECLARED"
        index.append(f"{label} | {spdx}")
        if crate["authors"]:
            index.append(f"    authors: {', '.join(crate['authors'])}")
        if crate["repository"]:
            index.append(f"    {crate['repository']}")

        for path in legal_files(folder, crate["license_file"]):
            texts.setdefault(read_text(path), []).append(f"{label}: {path.relative_to(folder)}")
        if not ships_license(folder, crate["license_file"]):
            review.append(
                f"{label} ({spdx}): the crate ships no license file, check that LICENSES/supplemental.txt covers it"
            )
            incomplete.append(f"{label} | {spdx}")
            incomplete += [f"    {line}" for line in copyright_lines(folder)]
        if not crate["license"]:
            review.append(f"{label}: no SPDX expression in Cargo.toml")

    rule = "=" * 80
    out = [
        f"Third-party notices for airsub ({target})",
        "",
        f"Covers the crates of: {', '.join(manifests)}",
        "Generated from the vendored crate sources. Build-time crates are listed too.",
        "The full source of every crate is in vendor/ of the corresponding source archive.",
        "",
        rule,
        "Crates: name, version | SPDX expression from Cargo.toml",
        rule,
        *index,
    ]
    if incomplete:
        out += ["", rule, "Crates that ship no license file, with copyright lines found in them"]
        out += ["See also LICENSES/supplemental.txt", rule]
        out += incomplete
    for text, origins in texts.items():
        out += ["", rule, *origins, rule, text]
    return "\n".join(out) + "\n", review


def source_note(name, version, target, source, rustc):
    folder = source.name.removesuffix(".tar.gz")
    camera = ""
    if "windows" in target:
        camera = f"""\
  cargo build --frozen --release --target {target} --manifest-path {CAMERA_WINDOWS}

The last command builds camera/{CAMERA_DLL}. See docs/camera-windows.md.
"""
    elif "apple-darwin" in target:
        camera = """
The camera extension is not in this archive, because it has to be signed by whoever builds it.
Its source is in native/macos. See docs/camera-macos.md.
"""
    return f"""\
{name} {version} ({target})

이 실행 파일에 대응하는 소스 코드입니다. 의존성 소스와 빌드 스크립트도 들어 있습니다.
실행 파일을 받은 곳에서 추가 비용 없이 함께 받을 수 있습니다.

The complete corresponding source, including all dependencies, is offered at no extra charge
from the same place as this binary:

  {source.name}
  SHA-256: {sha256(source)}

Rebuild offline (system packages are listed in docs/development.md):

  tar -xzf {source.name}
  cd {folder}
  cargo build --frozen --release --target {target}
{camera}
Built with {rustc}.
The release build also passed rustc --remap-path-prefix, which only hides local build paths.

{name} as a whole is licensed under {LICENSE_ID} and comes with NO WARRANTY.
See LICENSE, NOTICE.md, LICENSES/ and THIRD-PARTY-NOTICES.txt.
"""


def build_file(stage, work, sysroot, target, manifest, filename):
    """Builds one of the crates from the staged source and returns the file that it is wanted for."""
    build = work / "build"
    env = os.environ.copy()
    # Replaces RUSTFLAGS from the environment and from cargo config, so personal flags such as
    # target-cpu=native stay out of releases. Panic messages would otherwise contain local paths.
    # With the rust-src component installed, that includes standard library paths under the sysroot.
    rust_src = sysroot / "lib/rustlib/src/rust"
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(  # The unit separator allows spaces in paths.
        (f"--remap-path-prefix={work}=/build", f"--remap-path-prefix={rust_src}=/rustc")
    )
    options = ("--frozen", "--release", "--manifest-path", manifest, "--target", target)
    cargo("build", *options, "--target-dir", str(build), cwd=stage, env=env)
    built = build / target / "release" / filename
    if not built.is_file():
        fail(f"cargo did not produce {built}")
    return built


def package_binary(name, version, target, stage, work, out, source, rustc, sysroot):
    windows = "windows" in target
    executable = f"{name}.exe" if windows else name
    binaries = [build_file(stage, work, sysroot, target, APP, executable)]

    folder = work / f"{name}-{version}-{target}"
    folder.mkdir()
    shutil.copy(binaries[0], folder)
    if windows:
        # The scripts look for the library next to themselves.
        binaries.append(build_file(stage, work, sysroot, target, CAMERA_WINDOWS, CAMERA_DLL))
        (folder / "camera").mkdir()
        for path in (binaries[1], *sorted((stage / CAMERA_WINDOWS).parent.glob("*.ps1"))):
            shutil.copy(path, folder / "camera")
    for doc in (*BINARY_DOCS, DESKTOP_ENTRY) if "linux" in target else BINARY_DOCS:
        copy = folder / doc
        copy.parent.mkdir(exist_ok=True)
        shutil.copy(stage / doc, copy)
    for docs in BINARY_DOC_DIRS:
        shutil.copytree(stage / docs, folder / docs)
    notices, review = third_party_notices(stage, target)
    (folder / "THIRD-PARTY-NOTICES.txt").write_text(notices, encoding="utf-8")
    (folder / "SOURCE.txt").write_text(source_note(name, version, target, source, rustc), encoding="utf-8")

    # The Rust standard library is linked in too; the toolchain ships its notices.
    std_notices = sysroot / "share/doc/rust/COPYRIGHT-library.html"
    if std_notices.is_file():
        shutil.copy(std_notices, folder / "RUST-STANDARD-LIBRARY-NOTICES.html")
    else:
        review.append(f"Rust standard library: {std_notices} not found, add its notices by hand")
    if target.endswith("windows-gnu"):
        review.append(
            "MinGW-w64 runtime and libgcc: linked statically, check that LICENSES/mingw-w64.txt and"
            " LICENSES/GCC-RUNTIME-EXCEPTION.txt fit the toolchain"
        )
    for binary in binaries:
        data = binary.read_bytes()
        if os.fsencode(Path.home()) in data:
            review.append(f"{binary.name}: contains the path of your home directory")
        for library in sorted(set(MINGW_DLL.findall(data))) if windows else ():
            review.append(f"{binary.name}: seems to need {library.decode()}, which Windows does not have")

    archive = out / (folder.name + (".zip" if windows else ".tar.gz"))
    (make_zip if windows else make_tar)(folder, archive)
    return archive, review


def main():
    parser = argparse.ArgumentParser(description="Build a local airsub release under target/packages/.")
    parser.add_argument(
        "--target",
        action="append",
        metavar="TRIPLE",
        help="Rust target to build; repeat for several (default: this machine)",
    )
    args = parser.parse_args()

    files = collect_sources()
    crates = {path: tomllib.loads((ROOT / path).read_text(encoding="utf-8"))["package"] for path in MANIFESTS}
    name, version = crates[APP]["name"], crates[APP]["version"]
    for path, package in crates.items():
        if package.get("license") != LICENSE_ID:
            fail(f"{path} must declare license = \"{LICENSE_ID}\"")

    rustc = subprocess.check_output(["rustc", "-vV"], encoding="utf-8")
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], encoding="utf-8").strip())
    host = re.search(r"^host: (.+)$", rustc, re.M)[1]
    targets = list(dict.fromkeys(args.target or [host]))
    for target in targets:
        if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", target):
            fail(f"not a target triple: {target}")

    packages = ROOT / "target" / "packages"
    final = packages / f"{name}-{version}"
    if final.exists():
        fail(f"{final} already exists; move it away first")
    packages.mkdir(parents=True, exist_ok=True)

    # Work happens in a temporary folder, so a failed run never leaves a half-finished release.
    with tempfile.TemporaryDirectory(prefix="work-", dir=packages) as temporary:
        work = Path(temporary)
        out = work / "out"
        out.mkdir()
        stage = work / f"{name}-{version}-source"
        for path in files:
            copy = stage / path.relative_to(ROOT)
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(path, copy)

        if not (stage / "vendor").is_dir():
            sync = [f"--sync={manifest}" for manifest in MANIFESTS if manifest != APP]
            config = cargo("vendor", "--locked", "--versioned-dirs", *sync, "vendor", cwd=stage)
            if tomllib.loads(config) != VENDOR_CONFIG:
                fail("cargo vendor did not print the expected source configuration")
            (stage / ".cargo").mkdir()
            (stage / ".cargo" / "config.toml").write_text(config, encoding="utf-8")

        reviews = [f"[source] {item}" for item in check_vendored(stage)]

        # Archived before building, so nothing that a build writes can end up in it.
        source = out / f"{stage.name}.tar.gz"
        print(f"writing {source.name}", file=sys.stderr, flush=True)
        make_tar(stage, source)

        archives = [source]
        for target in targets:
            archive, review = package_binary(
                name, version, target, stage, work, out, source, rustc.splitlines()[0], sysroot
            )
            archives.append(archive)
            reviews += [f"[{target}] {item}" for item in review]

        sums = "".join(f"{sha256(path)}  {path.name}\n" for path in archives)
        (out / "SHA256SUMS").write_text(sums, encoding="utf-8")
        if reviews:
            (out / "REVIEW.txt").write_text("\n".join(reviews) + "\n", encoding="utf-8")
        out.rename(final)

    print(f"\n{final}")
    for path in sorted(final.iterdir()):
        print(f"  {path.name}")
    if reviews:
        print(f"\nCheck by hand before publishing ({len(reviews)}, also in REVIEW.txt):")
        for item in reviews:
            print(f"  {item}")


if __name__ == "__main__":
    try:
        main()
    except (subprocess.CalledProcessError, OSError) as error:
        fail(error)
