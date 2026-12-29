"""Checks the bundle without a Mac: python3 -B -m unittest discover -s native/macos"""

import plistlib
import re
import tempfile
import unittest
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path

import build_app

NAMES = build_app.Names(build_app.BUNDLE_ID, "ABCDE12345")


class Bundle(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        for name in (build_app.PROGRAM, build_app.EXTENSION):
            (self.work / name).write_bytes(name.encode())
        self.profile = self.work / "test.provisionprofile"
        self.profile.write_bytes(b"profile")
        self.app = self.work / "Test.app"
        self.extension = build_app.assemble(self.app, self.work, NAMES, "1.2.3", "45", self.profile)

    def info(self, bundle):
        return plistlib.loads((bundle / "Contents" / "Info.plist").read_bytes())

    def test_everything_is_where_macos_looks_for_it(self):
        files = {str(p.relative_to(self.app)) for p in self.app.rglob("*") if p.is_file()}
        inner = f"Contents/Library/SystemExtensions/{NAMES.extension}.systemextension/Contents"
        self.assertEqual(
            files,
            {
                "Contents/Info.plist",
                "Contents/MacOS/airsub-camera",
                "Contents/Resources/LICENSE",
                "Contents/Resources/NOTICE.md",
                "Contents/Resources/airsub.icns",
                "Contents/embedded.provisionprofile",
                f"{inner}/Info.plist",
                f"{inner}/MacOS/airsub-camera-extension",
            },
        )
        for bundle in (self.app, self.extension):
            program = bundle / "Contents" / "MacOS" / self.info(bundle)["CFBundleExecutable"]
            self.assertEqual(program.read_bytes(), program.name.encode())

    def test_the_app_has_its_icon(self):
        icon = self.app / "Contents" / "Resources" / self.info(self.app)["CFBundleIconFile"]
        self.assertEqual(icon.read_bytes()[:4], b"icns")
        self.assertNotIn("CFBundleIconFile", self.info(self.extension))

    def test_identifiers_fit_together(self):
        app, extension = self.info(self.app), self.info(self.extension)
        self.assertEqual(app["CFBundlePackageType"], "APPL")
        self.assertEqual(extension["CFBundlePackageType"], "SYSX")
        self.assertEqual(extension["CFBundleIdentifier"], app["CFBundleIdentifier"] + ".extension")
        self.assertEqual(self.extension.name, extension["CFBundleIdentifier"] + ".systemextension")
        self.assertTrue(extension["NSSystemExtensionUsageDescription"])
        for info in (app, extension):
            self.assertEqual((info["CFBundleShortVersionString"], info["CFBundleVersion"]), ("1.2.3", "45"))
        entitlements = build_app.extension_entitlements(NAMES)
        self.assertIs(entitlements["com.apple.security.app-sandbox"], True)
        (group,) = entitlements["com.apple.security.application-groups"]
        service = extension["CMIOExtension"]["CMIOExtensionMachServiceName"]
        self.assertTrue(group.startswith("ABCDE12345.") and service.startswith(group + "."))

    def test_the_programs_agree_with_the_bundle(self):
        manifest = (build_app.HERE / "Cargo.toml").read_text(encoding="utf-8")
        self.assertEqual(
            re.findall(r'\[\[bin\]\]\nname = "(.+)"', manifest), [build_app.PROGRAM, build_app.EXTENSION]
        )
        request = (build_app.HERE / "src/setup/request.rs").read_text(encoding="utf-8")
        self.assertIn('"{app}.extension"', request)
        shared = (build_app.ROOT / "src/camera/macos/shared.rs").read_text(encoding="utf-8")
        self.assertIn(f'CAMERA_NAME: &str = "{build_app.APP}"', shared)


class Input(unittest.TestCase):
    def profile(self, **changes):
        entitlements = build_app.app_entitlements(NAMES) | changes
        return {"TeamIdentifier": ["ABCDE12345"], "Entitlements": entitlements}

    def test_profiles(self):
        build_app.check_profile(self.profile(), NAMES)
        identifier = "com.apple.application-identifier"
        build_app.check_profile(self.profile(**{identifier: "ABCDE12345.*"}), NAMES)
        for profile, expected in (
            (self.profile() | {"TeamIdentifier": ["OTHER"]}, "team"),
            (self.profile(**{identifier: "ABCDE12345.other"}), "not for"),
            (self.profile(**{build_app.INSTALL: False}), "capability"),
            ({}, "team"),
        ):
            with self.assertRaisesRegex(SystemExit, expected):
                build_app.check_profile(profile, NAMES)

    def test_wrong_names(self):
        for bundle_id, team in (("airsub", "ABCDE12345"), ("a/../b.c", "ABCDE12345"), ("a.b", "abcde12345")):
            with self.assertRaises(SystemExit):
                build_app.Names(bundle_id, team)

    def test_options(self):
        signed = ["--team", "ABCDE12345", "--identity", "Me", "--profile", "x"]
        self.assertEqual(build_app.parse(signed).team, "ABCDE12345")
        self.assertTrue(build_app.parse(["--unsigned"]).unsigned)
        for wrong in ([], signed[:4], ["--unsigned", *signed], ["--unsigned", "--build", "x"],
                      ["--unsigned", "--target", "x86_64-unknown-linux-gnu"]):  # fmt: skip
            with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
                build_app.parse(wrong)


if __name__ == "__main__":
    unittest.main()
