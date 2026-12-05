import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
INSTALL = ROOT / "packaging/linux/install.py"
BUILD = ROOT / "scripts/build-linux-package.py"
DEST = Path("usr/share/gds-mail/google-oauth.json")
EXPECTED = {"installed": {"client_id": "example.apps.googleusercontent.com", "client_secret": "fixture-client"}}


class MailPackageTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.tmp = Path(directory.name)
        self.binaries = self.tmp / "binaries"
        self.binaries.mkdir()
        (self.binaries / "gds-mail").touch()
        self.client = self.tmp / "registration file, with punctuation.json"
        self.client.write_text(json.dumps({
            "installed": {
                **EXPECTED["installed"],
                "token_uri": "https://unused.example.test/token",
                "unrelated": "private-fixture-marker",
            },
            "refresh_token": "private-fixture-marker",
        }))
        self.staging = self.tmp / "stage"

    def stage(self, *args, component="mail"):
        return subprocess.run([sys.executable, str(INSTALL), str(self.staging), str(self.binaries),
                               "--component", component, *args], capture_output=True, text=True)

    def test_optional_registration_in_fresh_and_reused_staging(self):
        original = self.client.read_bytes()
        result = self.stage("--google-oauth-client", str(self.client))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([path.name for path in (self.staging / "usr/bin").iterdir()], ["gds-mail"])
        installed = self.staging / DEST
        self.assertEqual(json.loads(installed.read_bytes()), EXPECTED)
        self.assertEqual(installed.stat().st_mode & 0o777, 0o644)
        self.assertEqual(self.client.read_bytes(), original)
        self.assertNotIn("fixture-client", result.stdout + result.stderr)
        self.assertEqual(self.stage().returncode, 0)
        self.assertFalse(installed.exists())

    def test_invalid_or_non_mail_input_is_rejected_without_printing_values(self):
        for content in [
            b'{"installed": private-fixture-marker',
            b'{"web":{"client_secret":"private-fixture-marker"}}',
            b'{"installed":{"client_id":"private-fixture-marker","client_secret":" "}}',
            b'{"installed":{"client_id":"contains space","client_secret":"private-fixture-marker"}}',
            b'{"installed":{"client_id":null,"client_secret":"private-fixture-marker"}}',
        ]:
            with self.subTest(content=content):
                self.client.write_bytes(content)
                result = self.stage("--google-oauth-client", str(self.client))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("--google-oauth-client", result.stderr)
                self.assertNotIn("private-fixture-marker", result.stdout + result.stderr)
                self.assertFalse((self.staging / DEST).exists())
        self.assertIn("readable file", self.stage("--google-oauth-client", str(self.tmp / "missing")).stderr)
        self.assertIn("requires --component mail", self.stage("--google-oauth-client", str(self.client),
                                                              component="all").stderr)
        bad_build = subprocess.run([sys.executable, str(BUILD), "debian", "--google-oauth-client", str(self.client)],
                                   capture_output=True, text=True)
        self.assertNotEqual(bad_build.returncode, 0)
        self.assertIn("requires --component mail", bad_build.stderr)

    def test_development_launcher_starts_the_mail_binary_with_its_runtime(self):
        target = self.tmp / "Cargo target"
        binary = target / "debug/gds-mail"
        binary.parent.mkdir(parents=True)
        binary.write_text('#!/bin/sh\nprintf "%s\\n" "$MAIL_RUNTIME_TEST" "$@"\n')
        binary.chmod(0o755)
        runtime = self.tmp / "mail runtime"
        runtime.write_text('#!/bin/sh\nexport MAIL_RUNTIME_TEST=mail\nexec "$@"\n')
        runtime.chmod(0o755)
        env = dict(os.environ, HOME=str(self.tmp), XDG_STATE_HOME=str(self.tmp / "state"),
                   XDG_DATA_HOME=str(self.tmp / "data"), CARGO_TARGET_DIR=str(target),
                   GDS_DEV_RUNTIME="/bin/false", GDS_MAIL_DEV_RUNTIME=str(runtime))
        install = [sys.executable, str(ROOT / "scripts/install-dev.py")]
        subprocess.run([*install, "mail"], env=env, check=True, capture_output=True)
        launcher = self.tmp / ".local/bin/gds-mail"
        desktop = self.tmp / "data/applications/io.github.GanDesktop.Mail.desktop"
        self.assertIn(f'Exec="{launcher}" -- %U', desktop.read_text())
        result = subprocess.check_output([launcher, "--", "message with spaces.eml"], env=env, text=True)
        self.assertEqual(result.splitlines(), ["mail", "--", "message with spaces.eml"])
        subprocess.run([*install, "--remove", "mail"], env=env, check=True, capture_output=True)
        self.assertFalse(launcher.exists())
        self.assertFalse(desktop.exists())

    def test_microsoft_package_accepts_only_the_public_id_and_supports_both_providers(self):
        client_id = str(uuid.uuid4())
        microsoft = self.tmp / "Microsoft registration.json"
        dest = self.staging / DEST.with_name("microsoft-oauth.json")
        microsoft.write_text(json.dumps({"client_id": client_id.upper()}))
        result = self.stage("--google-oauth-client", str(self.client), "--microsoft-oauth-client", str(microsoft))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(dest.read_bytes()), {"client_id": client_id})
        self.assertEqual(dest.stat().st_mode & 0o777, 0o644)
        self.assertEqual(json.loads((self.staging / DEST).read_bytes()), EXPECTED)
        self.assertEqual(self.stage("--google-oauth-client", str(self.client)).returncode, 0)
        self.assertFalse(dest.exists())
        for invalid in ({"client_id": client_id, "client_secret": "private-fixture-marker"},
                        {"client_id": "private-fixture-marker"}, {"client_id": str(uuid.UUID(int=0))}):
            microsoft.write_text(json.dumps(invalid))
            result = self.stage("--microsoft-oauth-client", str(microsoft))
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("--microsoft-oauth-client", result.stderr)
            self.assertNotIn("private-fixture-marker", result.stderr)
        self.assertIn("requires --component mail", self.stage("--microsoft-oauth-client", str(microsoft),
                                                               component="files").stderr)

    def test_builder_mounts_only_minimal_registration_and_removes_it_afterward(self):
        build = runpy.run_path(str(BUILD))["main"]
        project = self.tmp / "source"
        project.mkdir()
        for name in ("packaging", "Cargo.toml"):
            (project / name).symlink_to(ROOT / name)
        build.__globals__["__file__"] = str(project / "scripts/build-linux-package.py")
        mount_source = []
        microsoft = self.tmp / "Microsoft registration.json"
        public = {"client_id": str(uuid.uuid4())}
        microsoft.write_text(json.dumps(public))

        def inspect(command, **kwargs):
            self.assertNotIn("private-fixture-marker", str(command))
            self.assertNotIn("fixture-client", str(command))
            self.assertNotIn(str(self.client), str(command))
            if command[1] != "run":
                return
            for provider, expected in (("google", EXPECTED), ("microsoft", public)):
                target = f"/run/gds-mail-{provider}-oauth.json"
                mount, = [v for v in command if f"target={target}," in v]
                self.assertTrue(mount.endswith(",readonly"))
                path = Path(mount.split("source=", 1)[1].split(",target=", 1)[0])
                self.assertEqual(json.loads(path.read_bytes()), expected)
                self.assertIn(f"GDS_MAIL_{provider.upper()}_OAUTH_CLIENT={target}", command)
                mount_source.append(path)

        argv = [str(BUILD), "debian", "--component", "mail", "--google-oauth-client", str(self.client),
                "--microsoft-oauth-client", str(microsoft)]
        with mock.patch.object(sys, "argv", argv), mock.patch("shutil.which", return_value="/engine"), \
             mock.patch("subprocess.check_output", return_value="abc123"), mock.patch("subprocess.run", side_effect=inspect):
            build()
        self.assertEqual(len(mount_source), 2)
        self.assertFalse(any(path.exists() for path in mount_source))


if __name__ == "__main__":
    unittest.main()
