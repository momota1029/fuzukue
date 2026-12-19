"""Offline checks for preview assembly, platform selection and installation."""

import io
import os
import runpy
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILD = runpy.run_path(str(HERE / "prepare-v3.py"))
TAG = "v3.0.0-preview.1"
ARCHIVES = BUILD["ARCHIVES"]


class Preview(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.home = root / "test home"
        self.home.mkdir()
        self.out = root / "release"
        self.input = root / "artifacts"
        self.input.mkdir()

        # Windows PowerShell can use backslashes in archive names.
        with zipfile.ZipFile(self.input / ARCHIVES["WINDOWS"], "w") as bundle:
            names = [
                "Start.cmd",
                "Start-WSL.cmd",
                "Install.ps1",
                "data/target/release/examples/yumark_canvas.exe",
                *("data/target/release/" + b + ".exe" for b in BUILD["PROGRAMS"][:-1]),
                *("data/linux/" + b for b in BUILD["PROGRAMS"]),
                *("data/" + f for f in BUILD["RESOURCES"]),
            ]
            for name in names:
                bundle.writestr(("Fuzukue-v3/" + name).replace("/", "\\"), b"stub")
            bundle.write(HERE.parent / "install-v3-linux.sh", "Fuzukue-v3/Install.sh")

        for key in ("ARM64", "INTEL"):
            with tarfile.open(self.input / ARCHIVES[key], "w:gz") as bundle:
                names = [
                    "MacOS/fuzukue",
                    *("MacOS/" + b for b in BUILD["PROGRAMS"]),
                    *("Resources/" + f for f in BUILD["RESOURCES"]),
                ]
                for name in names:
                    info = tarfile.TarInfo("Fuzukue v3.app/Contents/" + name)
                    info.mode = 0o755 if name.startswith("MacOS/") else 0o644
                    info.size = len(key)
                    bundle.addfile(info, io.BytesIO(key.encode()))
        BUILD["prepare"](self.input, self.out, TAG)

        self.bin = root / "bin"
        self.bin.mkdir()
        # Only the installer branching is simulated. The packaging job runs
        # the actual Mac signature check before and after archive extraction.
        for name, impl in {
            "uname": 'if [ "$1" = -sm ]; then echo "$OS $CPU"; else echo "$CPU"; fi',
            "sysctl": "echo 0",
            "sw_vers": "echo 15.0",
            "codesign": 'test -x "$4/Contents/MacOS/fuzukue"',
            "curl": (
                f"base=https://github.com/momota1029/fuzukue/releases/download/{TAG}\n"
                'if [ "$6" = "$base/SHA256SUMS-intel" ]; then FILE=SHA256SUMS-intel; fi\n'
                'test "$6" = "$base/$FILE"\n'
                'test "$7" = -o\ncp "$RELEASE/$FILE" "$8"'
            ),
        }.items():
            cmd = self.bin / name
            cmd.write_text("#!/bin/sh\nset -eu\n" + impl + "\n")
            cmd.chmod(0o755)

    def install(self, key, *, success=True):
        cpu = "arm64" if key == "ARM64" else "x86_64"
        env = {
            "HOME": str(self.home),
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "OS": "Linux" if key == "WSL" else "Darwin",
            "CPU": cpu,
            "FILE": ARCHIVES[key],
            "RELEASE": str(self.out),
        }
        result = subprocess.run(
            ["bash", self.out / "install-v3.sh"],
            env=env,
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode == 0, success, result)
        return result

    def test_archives_match_and_have_no_windows_files_in_linux(self):
        windows = ARCHIVES["WINDOWS"]
        self.assertEqual(
            (self.input / windows).read_bytes(), (self.out / windows).read_bytes()
        )
        with tarfile.open(self.out / ARCHIVES["WSL"]) as bundle:
            self.assertFalse(any(name.endswith(".exe") for name in bundle.getnames()))
        bootstrap = (self.out / "install-v3.ps1").read_text()
        self.assertIn(BUILD["checksum"](self.out / windows), bootstrap)

    def test_linux_menu_and_existing_customization(self):
        self.install("WSL")
        menu = self.home / ".local/share/applications/fuzukue-v3.desktop"
        launcher = self.home / ".local/bin/fuzukue"
        self.assertIn(f'Exec="{launcher}"', menu.read_text())
        self.assertTrue(os.access(launcher, os.X_OK))
        menu.write_text("custom")
        self.install("WSL")
        self.assertEqual(menu.read_text(), "custom")

    def test_apple_silicon_and_existing_command(self):
        old = self.bin / "fuzukue"
        old.write_text("old")
        old.chmod(0o755)
        self.install("ARM64")
        self.assertEqual(old.read_text(), "old")
        self.assertFalse((self.home / ".local/bin/fuzukue").exists())
        app = self.home / "Applications/Fuzukue v3.app/Contents/MacOS/fuzukue"
        self.assertEqual(app.read_text(), "ARM64")

    def test_intel_and_modified_app(self):
        self.install("INTEL")
        self.install("INTEL")
        command = self.home / ".local/bin/fuzukue"
        self.assertEqual(command.read_text(), "INTEL")
        command.write_text("modified")
        self.install("INTEL", success=False)
        self.assertEqual(command.read_text(), "modified")

    def test_deferred_intel(self):
        self.out = self.out.parent / "staged"
        BUILD["prepare"](self.input, self.out, TAG, defer_intel=True)
        self.install("INTEL", success=False)
        self.assertFalse(list(self.home.iterdir()))
        name = ARCHIVES["INTEL"]
        archive = self.out / name
        archive.write_bytes((self.input / name).read_bytes())
        manifest = self.out / "SHA256SUMS-intel"
        manifest.write_text(f"{BUILD['checksum'](archive)}  wrong-name\n")
        self.install("INTEL", success=False)
        manifest.write_text(f"{BUILD['checksum'](archive)}  {name}\n")
        self.install("INTEL")
        self.assertEqual((self.home / ".local/bin/fuzukue").read_text(), "INTEL")

    def test_corrupt_download_stops_before_extracting(self):
        for key in ("WSL", "ARM64", "INTEL"):
            (self.out / ARCHIVES[key]).write_bytes(b"changed")
            result = self.install(key, success=False)
            self.assertIn("checksum mismatch", result.stderr)
        self.assertFalse(list(self.home.iterdir()))


if __name__ == "__main__":
    unittest.main()
