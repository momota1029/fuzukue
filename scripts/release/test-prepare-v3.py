"""Offline checks for preview assembly, platform selection and installation."""

import io
import os
import runpy
import shutil
import struct
import subprocess
import sys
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
                "Start.exe",
                "Start.cmd",
                "Start-WSL.cmd",
                "Install.ps1",
                "data/scripts/fuzukue-v3.ps1",
                "data/target/release/examples/yumark_canvas.exe",
                "data/target/release/fuzukue-v3-server.exe",
                "data/target/release/yumark-app.exe",
                "data/target/release/yulang-lsp.exe",
                *("data/linux/" + b for b in BUILD["PROGRAMS"]),
                *("data/" + f for f in BUILD["RESOURCES"]),
            ]
            for name in names:
                bundle.writestr(("Fuzukue-v3/" + name).replace("/", "\\"), b"stub")
            bundle.write(HERE.parent / "install-v3-linux.sh", "Fuzukue-v3/Install.sh")

        for key in ("ARM64", "INTEL"):
            self.bundle_mac(key)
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

    def bundle_mac(self, key, extra=()):
        with tarfile.open(self.input / ARCHIVES[key], "w:gz") as bundle:
            resources = (*BUILD["RESOURCES"], *extra)
            names = [
                "MacOS/fuzukue",
                *(
                    "MacOS/" + b
                    for b in BUILD["PROGRAMS"]
                    if b != "fuzukue-v3-client"
                ),
                *("Resources/" + f for f in resources),
            ]
            for name in names:
                info = tarfile.TarInfo("Fuzukue v3.app/Contents/" + name)
                info.mode = 0o755 if name.startswith("MacOS/") else 0o644
                info.size = len(key)
                bundle.addfile(info, io.BytesIO(key.encode()))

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

    def bundle_cards(self, key, *, app=None, mode=0o755):
        prefix = "Fuzukue Card Editor/"
        path = self.input / BUILD["CARD_ARCHIVES"][key]
        with tarfile.open(path, "w:gz") as kit:
            with tarfile.open(self.input / ARCHIVES[app or key]) as desktop:
                for item in desktop:
                    stream = desktop.extractfile(item)
                    item.name = prefix + item.name
                    kit.addfile(item, stream)
            for name, source in BUILD["CARD_RESOURCES"].items():
                data = source.read_bytes()
                info = tarfile.TarInfo(prefix + name)
                info.size = len(data)
                info.mode = mode if name.endswith(".command") else 0o644
                kit.addfile(info, io.BytesIO(data))

    def test_cards_match_desktop_and_are_in_the_release_manifest(self):
        for key in BUILD["CARD_ARCHIVES"]:
            self.bundle_cards(key)
        out = self.out.with_name("with cards")
        BUILD["prepare"](self.input, out, TAG, cards=True)
        hashes = (out / "SHA256SUMS").read_text().splitlines()
        for name in BUILD["CARD_ARCHIVES"].values():
            self.assertIn(BUILD["checksum"](self.input / name) + "  " + name, hashes)
        for name in ARCHIVES.values():
            self.assertEqual(BUILD["checksum"](out / name), BUILD["checksum"](self.out / name))

    def test_cards_cannot_mix_architectures_or_lose_the_launcher(self):
        check = BUILD["check_cards"]
        name = BUILD["CARD_ARCHIVES"]["ARM64"]
        desktop = self.input / ARCHIVES["ARM64"]
        self.bundle_cards("ARM64", app="INTEL")
        with self.assertRaisesRegex(ValueError, "matching signed app"):
            check(self.input / name, desktop)
        self.bundle_cards("ARM64", mode=0o644)
        with self.assertRaisesRegex(ValueError, "card launcher"):
            check(self.input / name, desktop)

    def test_update_size_includes_the_limit_used_by_existing_clients(self):
        limit = 192 * 1024 * 1024
        path = self.input / "desktop.zip"
        with path.open("wb") as archive:
            archive.truncate(limit)
        BUILD["check_update_size"](path)
        for size in (0, limit + 1):
            with path.open("wb") as archive:
                archive.truncate(size)
            with self.subTest(size=size), self.assertRaisesRegex(ValueError, "desktop.zip"):
                BUILD["check_update_size"](path)

    def test_oversized_windows_bundle_cannot_publish_an_update_manifest(self):
        windows = self.input / ARCHIVES["WINDOWS"]
        output = self.out.with_name("too-large")
        with windows.open("ab") as bundle:
            bundle.truncate(192 * 1024 * 1024 + 1)
        with self.assertRaisesRegex(ValueError, "192 MiB"):
            BUILD["prepare"](self.input, output, TAG)
        self.assertFalse((output / "SHA256SUMS").exists())

    def test_windows_requires_one_gui_entry(self):
        windows = self.input / ARCHIVES["WINDOWS"]
        linux = self.input / ARCHIVES["WSL"]
        with zipfile.ZipFile(windows, "a") as bundle:
            bundle.writestr(r"Fuzukue-v3\data\target\release\fuzukue-v3-client.exe", b"old")
        with self.assertRaisesRegex(ValueError, "second client"):
            BUILD["package_linux"](windows, linux)
        with zipfile.ZipFile(windows, "w") as bundle:
            bundle.writestr("Fuzukue-v3/Install.ps1", b"stub")
        with self.assertRaisesRegex(ValueError, "Start[.]exe"):
            BUILD["package_linux"](windows, linux)

    def windows_setup(self, *, subsystem=2, flags=2, marker=True, payload=True, corrupt=False, reverse=False):
        # Minimal GUI PE header and raw .NET resources. No Windows runtime
        # or installer execution is needed for the offline staging tests.
        exe = bytearray(512)
        exe[:2] = b"MZ"
        struct.pack_into("<I", exe, 60, 128)
        exe[128:132] = b"PE\0\0"
        struct.pack_into("<HHH", exe, 128 + 20, 224, flags, 0x10b)
        struct.pack_into("<H", exe, 128 + 24 + 68, subsystem)
        windows = self.input / ARCHIVES["WINDOWS"]
        data = bytearray(windows.read_bytes())
        if corrupt:
            data[-1] ^= 1
        metadata = f"FUZUKUE_SETUP_ZIP_SHA256={BUILD['checksum'](windows)}\n".encode("ascii")
        resources = []
        if marker:
            resources.append(metadata)
        if payload:
            resources.append(data)
        if reverse:
            resources.reverse()
        for item in resources:
            exe.extend(struct.pack("<I", len(item)))
            exe.extend(item)
        return exe

    def test_windows_setup_staged_only_when_requested(self):
        name = "Fuzukue-Setup.exe"
        setup = self.input / name
        setup.write_bytes(self.windows_setup())
        old = self.out.with_name("legacy")
        BUILD["prepare"](self.input, old, TAG)
        self.assertFalse((old / name).exists())
        self.assertEqual((self.out / "SHA256SUMS").read_text(), (old / "SHA256SUMS").read_text())
        out = self.out.with_name("with setup")
        subprocess.run([sys.executable, "-B", HERE / "prepare-v3.py", "--windows-setup",
                        self.input, out, TAG], check=True)
        self.assertEqual((out / name).read_bytes(), setup.read_bytes())
        manifest = (out / "SHA256SUMS").read_text().splitlines()
        self.assertIn(f"{BUILD['checksum'](setup)}  {name}", manifest)
        self.assertEqual((out / "install-v3.ps1").read_bytes(), (old / "install-v3.ps1").read_bytes())

    def test_windows_setup_required_and_validated_before_copy(self):
        name = BUILD["WINDOWS_SETUP"]
        setup = self.input / name
        with self.assertRaises(FileNotFoundError):
            BUILD["prepare"](self.input, self.out.with_name("missing"), TAG, windows_setup=True)
        windows = self.input / ARCHIVES["WINDOWS"]
        digest = BUILD["checksum"](windows).encode()
        for label, binary, error in (
            ("not executable", b"stub", "GUI executable"),
            ("console", self.windows_setup(subsystem=3), "GUI executable"),
            ("DLL", self.windows_setup(flags=0x2002), "GUI executable"),
            ("no hash", self.windows_setup(marker=False), "ZIP hash"),
            ("wrong hash", self.windows_setup().replace(digest, b"0" * 64), "ZIP hash"),
            ("long hash", self.windows_setup().replace(digest, digest + b"0"), "ZIP hash"),
            ("no ZIP", self.windows_setup(payload=False), "ZIP resource"),
            ("wrong bytes", self.windows_setup(corrupt=True), "ZIP resource"),
            ("truncated", self.windows_setup()[:-1], "ZIP resource"),
        ):
            with self.subTest(label=label):
                setup.write_bytes(binary)
                out = self.out.with_name(label)
                with self.assertRaisesRegex(ValueError, error):
                    BUILD["prepare"](self.input, out, TAG, windows_setup=True)
                self.assertFalse((out / name).exists())
                self.assertFalse((out / "SHA256SUMS").exists())

    def test_windows_setup_streams_across_resource_boundaries(self):
        windows = self.input / ARCHIVES["WINDOWS"]
        with zipfile.ZipFile(windows, "a") as bundle:
            bundle.writestr("large", b"x" * (1024 * 1024))
        setup = self.input / BUILD["WINDOWS_SETUP"]
        for reverse in (False, True):
            exe = self.windows_setup(reverse=reverse)
            # Split either the metadata marker or the resource prefix across
            # two blocks. The first read starts after the PE subsystem.
            boundary = 128 + 24 + 70 + 1024 * 1024
            start = boundary - (6 if reverse else 16)
            exe[512:512] = bytes(start - 512)
            setup.write_bytes(exe)
            BUILD["check_windows_setup"](setup, windows, BUILD["checksum"](windows))
        setup.write_bytes(exe[:start + 1024 * 1024] + b"?" + exe[start + 1024 * 1024 + 1:])
        with self.assertRaisesRegex(ValueError, "ZIP resource mismatch"):
            BUILD["check_windows_setup"](setup, windows, BUILD["checksum"](windows))

    def test_mac_roman_family_needs_all_faces_and_license(self):
        archive = self.input / ARCHIVES["ARM64"]
        self.bundle_mac("ARM64", BUILD["ROMAN"])
        BUILD["check_mac"](archive)
        self.bundle_mac("ARM64", BUILD["ROMAN"][:-1])
        with self.assertRaisesRegex(ValueError, "Incomplete Latin Modern"):
            BUILD["check_mac"](archive)

    def test_windows_incomplete_family_stops_before_linux_archive(self):
        windows = self.input / ARCHIVES["WINDOWS"]
        linux = self.input / ARCHIVES["WSL"]
        with zipfile.ZipFile(windows, "a") as bundle:
            bundle.writestr("Fuzukue-v3/data/fonts/lmroman10-regular.otf", b"stub")
        with self.assertRaisesRegex(ValueError, "Incomplete Latin Modern"):
            BUILD["package_linux"](windows, linux)
        self.assertFalse(linux.exists())

    def test_missing_tex_license_rejects_the_archive(self):
        windows = self.input / ARCHIVES["WINDOWS"]
        with zipfile.ZipFile(windows, "a") as bundle:
            for name in (*BUILD["ROMAN"], *BUILD["TEX_FONTS"]):
                if not name.endswith("IPAex-LICENSE.txt"):
                    bundle.writestr("Fuzukue-v3/data/" + name, b"stub")
        with self.assertRaisesRegex(ValueError, "Incomplete TeX"):
            BUILD["package_linux"](windows, self.home / "missing.tar.gz")

    def test_complete_skill_set_survives_staging_and_upgrade(self):
        self.install("WSL")
        first = self.out
        bundle_path = self.input / ARCHIVES["WINDOWS"]
        with zipfile.ZipFile(bundle_path, "a") as bundle:
            bundle.writestr("Fuzukue-v3/data/" + BUILD["APP_SKILLS"][0], b"first")
        with self.assertRaisesRegex(ValueError, "Incomplete app skills"):
            BUILD["package_linux"](bundle_path, self.home / "partial.tar.gz")
        with zipfile.ZipFile(bundle_path, "a") as bundle:
            for name in BUILD["APP_SKILLS"][1:]:
                bundle.writestr("Fuzukue-v3/data/" + name, name.encode())
        self.out = first.parent / "with-skills"
        BUILD["prepare"](self.input, self.out, TAG)
        self.install("WSL")
        dest = (self.home / ".local/bin/fuzukue").resolve().parent.parent
        for name in BUILD["APP_SKILLS"]:
            self.assertTrue((dest / name).is_file())
        self.out = first
        self.install("WSL")

    def test_linux_recognizes_font_manifests_on_update(self):
        three = self.out
        self.install("WSL")
        command = self.home / ".local/bin/fuzukue"
        old = command.resolve().parent.parent
        self.assertEqual(len(list((old / "fonts").glob("*.otf"))), 3)

        with zipfile.ZipFile(self.input / ARCHIVES["WINDOWS"], "a") as bundle:
            for name in BUILD["ROMAN"]:
                path = ("Fuzukue-v3/data/" + name).replace("/", "\\")
                bundle.writestr(path, name.encode())

        eight = self.out = self.out.parent / "with-roman"
        BUILD["prepare"](self.input, self.out, TAG)
        self.install("WSL")
        new = command.resolve().parent.parent
        self.assertNotEqual(new, old)
        self.assertEqual(len(list((new / "fonts").glob("*.otf"))), 8)
        for name in BUILD["ROMAN"]:
            self.assertEqual((new / name).read_bytes(), name.encode())

        with zipfile.ZipFile(self.input / ARCHIVES["WINDOWS"], "a") as bundle:
            for name in BUILD["BASE_TEX_FONTS"]:
                bundle.writestr("Fuzukue-v3/data/" + name, name.encode())
        self.out = self.out.parent / "with-tex"
        BUILD["prepare"](self.input, self.out, TAG)
        self.install("WSL")
        tex = command.resolve().parent.parent
        self.assertNotEqual(tex, new)
        for name in BUILD["BASE_TEX_FONTS"]:
            self.assertEqual((tex / name).read_bytes(), name.encode())

        windows = self.input / ARCHIVES["WINDOWS"]
        installed = [(self.out, tex)]
        expected = list(BUILD["BASE_TEX_FONTS"])
        for group in ("ITALIC", "MONO", "OBLIQUE", "TERMES", "TINY", "FOOTNOTE", "SMALL_BOLD", "SCRIPT_BOLD"):
            names = BUILD[group]
            with self.subTest(group=group):
                first, *rest = names
                with zipfile.ZipFile(windows, "a") as bundle:
                    bundle.writestr("Fuzukue-v3/data/" + first, first.encode())
                if rest:
                    with self.assertRaisesRegex(ValueError, "Incomplete TeX"):
                        BUILD["package_linux"](windows, self.home / f"partial-{group}.tar.gz")
                    with zipfile.ZipFile(windows, "a") as bundle:
                        for name in rest:
                            bundle.writestr("Fuzukue-v3/data/" + name, name.encode())
                expected.extend(names)
                self.out = self.out.parent / f"with-{group}"
                BUILD["prepare"](self.input, self.out, TAG)
                self.install("WSL")
                current = command.resolve().parent.parent
                self.assertNotEqual(current, installed[-1][1])
                for name in expected:
                    self.assertEqual((current / name).read_bytes(), name.encode())
                installed.append((self.out, current))
        self.assertEqual(tuple(expected), BUILD["TEX_FONTS"])

        # The installer's digest must use the installed manifest even
        # when the next bundle no longer includes the optional fonts.
        for folder, path in reversed(installed[:-1]):
            self.out = folder
            self.install("WSL")
            self.assertEqual(command.resolve().parent.parent, path)
        self.out = three
        self.install("WSL")
        self.assertEqual(command.resolve().parent.parent, old)
        self.out = eight
        self.install("WSL")
        self.assertEqual(command.resolve().parent.parent, new)
        (new / "fonts/lmroman10-bold.otf").write_bytes(b"modified")
        self.out = three
        self.install("WSL", success=False)
        self.assertEqual(command.resolve().parent.parent, new)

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

    def test_mac_swap_preserves_launcher_and_rolls_back(self):
        self.install("INTEL")
        command = self.home / ".local/bin/fuzukue"
        plutil = self.bin / "plutil"
        plutil.write_text("#!/bin/sh\nif [ \"$2\" = CFBundleIdentifier ]; then echo com.fuzukue.v3; else printf '%040d' 0; fi\n")
        plutil.chmod(0o755)
        signing = self.bin / "codesign"
        original = signing.read_text()
        signing.write_text(original + 'if [ "$4" = "$HOME/Applications/Fuzukue v3.app" ]; then test "$(cat "$4/Contents/MacOS/fuzukue")" = INTEL; fi\n')
        self.install("ARM64", success=False)
        self.assertEqual(command.read_text(), "INTEL")
        signing.write_text(original)
        self.install("ARM64")
        self.assertEqual(command.read_text(), "ARM64")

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


class MacSupervisor(unittest.TestCase):
    """Run the bundled supervisor offline with only one GUI executable."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name).resolve() / "test home"
        app = self.home / "Fuzukue v3.app/Contents"
        self.start = app / "Resources/scripts/start-v3-linux.sh"
        self.start.parent.mkdir(parents=True)
        shutil.copyfile(HERE.parent / self.start.name, self.start)
        self.desk = self.home / "Library/Application Support/Fuzukue-v3"
        self.profile = ["--profile", str(self.desk / "client")]
        binaries = app / "MacOS"
        binaries.mkdir()
        for name, script in {
            "fuzukue": (
                'if [ "${3-}" = --choose-chat ]; then echo FUZUKUE_CHAT=demo; exit; fi\n'
                'printf "%s\\n" "$@" > "$HOME/client"\n'
                'echo "${FUZUKUE_DESKTOP-}" > "$HOME/desktop"'
            ),
            "fuzukue-v3-server": (
                'if [ "$1" = --check-agents ]; then echo local; exit; fi\n'
                'printf "%s\\n" "$@" > "$HOME/server"\n'
                'echo "LISTEN 127.0.0.1:12345 0123456789abcdef0123456789abcdef"\n'
                "exec sleep 5"
            ),
            "yumark-app": "exit 1",
            "yumark_canvas": "exit 1",
        }.items():
            path = binaries / name
            path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
            path.chmod(0o755)

    def launch(self, *args):
        subprocess.run(
            ["/bin/bash", self.start, *args],
            cwd=self.home,
            env={"HOME": str(self.home), "PATH": "/usr/bin:/bin", "OSTYPE": "darwin"},
            check=True,
            capture_output=True,
            timeout=8,
        )
        return (self.home / "client").read_text().splitlines()

    def test_connect_and_github_login_skip_server(self):
        remote = ["--connect", "127.0.0.1:12345", "--tls", "TLS directory"]
        self.assertEqual(self.launch(*remote), self.profile + remote)
        self.assertEqual(self.launch("--github-login"), ["--github-login"])
        self.assertFalse(self.desk.exists())
        self.assertFalse((self.home / "server").exists())

    def test_local_choices_and_explicit_backends(self):
        for args, backend, extra in (
            ([], "--demo", ["--remember-start", "demo"]),
            (["--demo"], "--demo", []),
            (["--codex"], "--local-codex", []),
            (["--agents"], "--agents", []),
        ):
            with self.subTest(args=args):
                self.assertEqual(
                    self.launch(*args),
                    self.profile + ["--connect", "127.0.0.1:12345"] + extra,
                )
                self.assertIn(backend, (self.home / "server").read_text().splitlines())
                self.assertEqual(
                    (self.home / "desktop").read_text().strip(),
                    "127.0.0.1:12345=0123456789abcdef0123456789abcdef",
                )
                self.assertFalse(list((self.desk / "desk").glob(".listen.*")))


if __name__ == "__main__":
    unittest.main()
