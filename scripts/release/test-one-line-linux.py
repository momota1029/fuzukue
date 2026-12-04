#!/usr/bin/env python3
"""Exercise the Linux one-line installer with native processes and offline releases."""

import contextlib
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
PLATFORM = "linux-x86_64"
OLD, NEW = "v0.1.0-beta.9", "v0.1.0-beta.10"
COMMITS = {OLD: "a" * 40, NEW: "b" * 40}
MANIFEST = "linux-release-manifest.json"
SUMS = "SHA256SUMS-linux"
INSTALLER = ROOT / "install.sh"

# Keep a native executable at /proc/<pid>/exe while Python handles the
# fixture protocol. Its child cannot outlive a rejected trial process.
RUNNER = r"""
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv) {
    pid_t owner = getpid();
    pid_t child = fork();
    if (child < 0) return 1;
    if (child == 0) {
        if (prctl(PR_SET_PDEATHSIG, SIGKILL) || getppid() != owner) _exit(1);
        char pid[32];
        snprintf(pid, sizeof(pid), "%d", owner);
        char **args = calloc(argc + 5, sizeof(char *));
        if (!args) _exit(1);
        args[0] = getenv("FIXTURE_PYTHON");
        args[1] = getenv("FIXTURE_DRIVER");
        args[2] = "--fixture-process";
        args[3] = pid;
        for (int i = 0; i < argc; i++) args[i + 4] = argv[i];
        execv(args[0], args);
        _exit(1);
    }
    int status;
    return waitpid(child, &status, 0) == child && WIFEXITED(status) ? WEXITSTATUS(status) : 1;
}
"""


def run_process(pid, executable, args):
    executable = Path(executable).resolve()
    tag = (executable.parent / "release").read_text().strip()
    commit = COMMITS[tag]
    home = Path(os.environ["HOME"])
    failure = (home / "fixture-failure").read_text().strip()
    if executable.name == "fuzukue":
        if args == ["--configure-external"]:
            (home / "fixture-settings").write_text("configured\n")
            return
        assert args[0] == "--package-trial" and args[2] == commit
        if failure == "app":
            sys.exit(1)
        if failure == "interrupt":
            owner_status = Path(f"/proc/{pid}/status").read_text().splitlines()
            installer_pid = next(int(line.split()[1]) for line in owner_status if line.startswith("PPid:"))
            os.kill(installer_pid, signal.SIGKILL)
        else:
            (Path(args[1]) / "app-ready").write_text(f"{pid} {commit}\n")
        marker = executable.parent.parent.parent / "package-update-trial"
        for _ in range(500):
            if not marker.exists():
                break
            time.sleep(0.1)
        return

    marker = Path(os.environ["FUZUKUE_LINUX_PACKAGE_TRIAL"])
    trial = marker.exists()

    class Server(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/self-update/health":
                self.send_error(503 if trial and marker.exists() else 404)
                return
            self.send_response(200)
            build = "bad" if tag == NEW and failure == "server" else commit
            self.send_header("X-Fuzukue-Build-Id", build)
            self.end_headers()
            self.wfile.write(pid.encode())

        def do_POST(self):
            assert self.path == "/self-update/package-shutdown"
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert str(body["pid"]) == pid and body["token"] == marker.read_text().strip()
            with (home / "fixture-shutdowns").open("a") as stream:
                stream.write(tag + "\n")
            busy = (home / "fixture-failure").read_text().strip() == "busy"
            self.send_response(409 if busy else 204)
            self.end_headers()
            if not busy:
                self.wfile.flush()
                # Exit after HTTP response and free the test-only listener.
                self.server.stopping = True

    host, port = os.environ["FUZUKUE_ADDR"].split(":")
    with HTTPServer((host, int(port)), Server) as server:
        server.stopping = False
        while not server.stopping:
            server.handle_request()


class LinuxInstall(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        job = tempfile.TemporaryDirectory()
        cls.addClassCleanup(job.cleanup)
        cls.runner = Path(job.name) / "runner"
        subprocess.run(["cc", "-x", "c", "-o", cls.runner, "-"], input=RUNNER, text=True, check=True)

    def setUp(self):
        job = tempfile.TemporaryDirectory()
        self.addCleanup(job.cleanup)
        root = Path(job.name)
        self.home = root / "Fixture Home"
        self.home.mkdir()
        self.base = self.home / ".local/share/fuzukue/desktop-install"
        self.current = self.base / "current"
        self.links = self.home / ".local/bin"
        self.fail_mode = self.home / "fixture-failure"
        self.fail_mode.write_text("")
        self.shutdowns = self.home / "fixture-shutdowns"
        self.fixture = root / "releases"
        (self.fixture / "api").mkdir(parents=True)
        self.env = {
            "HOME": str(self.home), "PATH": os.defpath, "LC_ALL": "C",
            "TMPDIR": str(root), "FIXTURE_PYTHON": sys.executable,
            "FIXTURE_DRIVER": str(Path(__file__).resolve()),
        }
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            self.port = listener.getsockname()[1]
        self.addCleanup(self.stop_processes)
        self.make_release(OLD)
        self.make_release(NEW)
        self.publish(OLD)

    def stop_processes(self):
        # Match only executable inodes extracted into this temporary home.
        binaries = list(self.base.glob("versions/release.*/fuzukue"))
        binaries += list(self.base.glob("versions/release.*/secretaire"))
        inodes = {(binary.stat().st_dev, binary.stat().st_ino) for binary in binaries}
        for proc in Path("/proc").iterdir():
            if proc.name.isdecimal():
                with contextlib.suppress(OSError):
                    exe = (proc / "exe").stat()
                    if (exe.st_dev, exe.st_ino) in inodes:
                        os.kill(int(proc.name), signal.SIGKILL)

    def make_release(self, tag, *, missing_helper=False):
        assets = self.fixture / "assets" / tag
        assets.mkdir(parents=True, exist_ok=True)
        artifacts = []
        for kind, binary in [("server", "secretaire"), ("linux-client", "fuzukue")]:
            archive = assets / f"{binary}-{tag}-{PLATFORM}.tar.gz"
            with tarfile.open(archive, "w:gz") as package:
                package.add(self.runner, arcname=binary)
                if binary == "fuzukue" and not missing_helper:
                    package.add(INSTALLER, arcname="install.sh")
            artifacts.append(dict(
                kind=kind, platform=PLATFORM, name=archive.name, size=archive.stat().st_size,
                sha256=hashlib.sha256(archive.read_bytes()).hexdigest(),
            ))
        (assets / MANIFEST).write_text(json.dumps(dict(
            schema_version=1, version=tag[1:], channel="beta", commit=COMMITS[tag],
            protocol=3, min_client_protocol=2, min_server_protocol=2, artifacts=artifacts,
        )))
        (assets / SUMS).write_text("".join(
            f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n"
            for file in sorted(assets.iterdir()) if file.name != SUMS
        ))
        (self.fixture / "api" / f"ref-{tag}.json").write_text(json.dumps(dict(
            ref=f"refs/tags/{tag}", object=dict(type="commit", sha=COMMITS[tag]),
        )))

    def publish(self, *tags):
        releases = []
        for tag in tags:
            files = (self.fixture / "assets" / tag).iterdir()
            releases.append(dict(
                tag_name=tag, draft=False, prerelease=True, assets=[dict(name=f.name) for f in files],
            ))
        (self.fixture / "api/releases-1.json").write_text(json.dumps(releases))

    def run_installer(self, *args, consent="", installed=False, success=True):
        script = self.current / "install.sh" if installed else INSTALLER
        result = subprocess.run(
            ["sh", script, "--fixture", self.fixture, "--test-port", str(self.port), *args],
            input=consent, text=True, capture_output=True, env=self.env, timeout=70,
        )
        if success:
            self.assertEqual(result.returncode, 0, (result.stdout, result.stderr))
        else:
            self.assertNotEqual(result.returncode, 0, (result.stdout, result.stderr))
        return result.stdout

    def install_and_start(self):
        self.run_installer("--stage-only")
        self.run_installer("--start-server", installed=True)
        self.assert_pair(OLD)

    def assert_pair(self, tag):
        self.assertEqual((self.current / "release").read_text().strip(), tag)
        self.assertEqual((self.current / "commit").read_text().strip(), COMMITS[tag])
        for binary in ("fuzukue", "secretaire"):
            self.assertEqual((self.links / binary).resolve(), self.current.resolve() / binary)
        self.assertFalse((self.base / "package-update-trial").exists())
        self.assertFalse((self.base / "pending").is_symlink())

    def test_streamed_install_rerun_and_uninstall(self):
        result = subprocess.run(
            ["sh", "-s", "--", "--fixture", self.fixture, "--test-port", str(self.port), "--stage-only"],
            input=INSTALLER.read_text(), text=True, env=self.env, capture_output=True, timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_pair(OLD)
        location = self.current.resolve()
        self.run_installer("--stage-only")
        self.assertEqual(self.current.resolve(), location)
        self.run_installer("--start-server", installed=True)
        self.run_installer("--uninstall", installed=True)
        self.run_installer("--uninstall")
        self.assertEqual(self.shutdowns.read_text(), OLD + "\n")
        self.assertFalse(self.current.is_symlink())
        self.assertFalse((self.links / "fuzukue").is_symlink())
        self.assertFalse((self.links / "secretaire").is_symlink())
        self.assertEqual((self.home / "fixture-settings").read_text(), "configured\n")
        self.assertTrue((self.home / "fuzukue-project").is_dir())

    def test_conflicting_cli_is_left_untouched(self):
        self.links.mkdir(parents=True)
        (self.links / "secretaire").write_text("independent executable\n")
        self.run_installer("--stage-only", success=False)
        self.assertFalse((self.links / "fuzukue").is_symlink())
        self.assertEqual((self.links / "secretaire").read_text(), "independent executable\n")

    def test_update_switches_both_with_consent(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.assertEqual(self.run_installer("--check-package", installed=True), NEW + "\n")
        self.run_installer("--update", installed=True)
        self.assert_pair(OLD)
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True)
        self.assertEqual(progress.splitlines()[-4:], ["reserving", "starting-server", "starting-app", "complete"])
        self.assert_pair(NEW)
        self.assertEqual(self.shutdowns.read_text(), OLD + "\n")

    def test_no_consent_or_opt_out_keeps_running_server(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.assertIn("staged", self.run_installer("--apply-package", NEW, installed=True, success=False))
        self.run_installer("--no-auto-update", installed=True)
        self.assertEqual(
            self.run_installer("--apply-package", NEW, installed=True, success=False), "opted-out\n",
        )
        self.run_installer("--resume-auto-update", installed=True)
        self.assert_pair(OLD)
        self.assertFalse(self.shutdowns.exists())

    def test_busy_server_keeps_both_programs(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.fail_mode.write_text("busy")
        before = (self.current / "server.pid").read_text()
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True, success=False)
        self.assertEqual(progress.splitlines()[-1], "busy")
        self.assert_pair(OLD)
        self.assertEqual((self.current / "server.pid").read_text(), before)

    def test_verification_failure_before_reserving(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        asset = self.fixture / "assets" / NEW / f"fuzukue-{NEW}-{PLATFORM}.tar.gz"
        payload = asset.read_bytes()
        asset.write_bytes(bytes([payload[0] ^ 1]) + payload[1:])
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True, success=False)
        self.assertIn("verification-error", progress)
        self.assertFalse(self.shutdowns.exists())
        self.assert_pair(OLD)

    def test_unrelated_loopback_server_is_never_asked_to_shut_down(self):
        self.run_installer("--stage-only")
        self.publish(OLD, NEW)
        requests = []

        class UnrelatedServer(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                self.send_response(200)
                self.send_header("X-Fuzukue-Build-Id", COMMITS[OLD])
                self.end_headers()
                self.wfile.write(str(os.getpid()).encode())

            def do_POST(self):
                requests.append(self.path)
                self.send_error(500)

        with HTTPServer(("127.0.0.1", self.port), UnrelatedServer) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                self.run_installer("--start-server", installed=True, success=False)
                progress = self.run_installer("--apply-package", NEW, consent="apply\n",
                                              installed=True, success=False)
                self.assertIn("server-stop-error", progress)
            finally:
                server.shutdown()
                worker.join()
        self.assertEqual(requests, [])
        self.assert_pair(OLD)

    def test_verified_archive_missing_helper_is_rejected(self):
        self.make_release(NEW, missing_helper=True)
        self.publish(NEW)
        self.run_installer("--stage-only", success=False)
        self.assertFalse(self.current.is_symlink())

    def test_start_recovers_interrupted_trial_and_allows_retry(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.fail_mode.write_text("interrupt")
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True, success=False)
        self.assertIn("starting-app", progress)
        self.assertEqual((self.current / "release").read_text().strip(), OLD)
        self.assertTrue((self.base / "pending").is_symlink())
        self.run_installer("--start-server", installed=True)
        self.assert_pair(OLD)
        self.fail_mode.write_text("")
        self.run_installer("--apply-package", NEW, consent="apply\n", installed=True)
        self.assert_pair(NEW)

    def test_wrong_server_build_restores_the_pair(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.fail_mode.write_text("server")
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True, success=False)
        self.assertEqual(progress.splitlines()[-3:], ["server-start-error", "rolling-back", "rolled-back"])
        self.assert_pair(OLD)

    def test_app_trial_failure_restores_and_can_retry(self):
        self.install_and_start()
        self.publish(OLD, NEW)
        self.fail_mode.write_text("app")
        before = (self.current / "server.pid").read_text()
        progress = self.run_installer("--apply-package", NEW, consent="apply\n", installed=True, success=False)
        self.assertEqual(progress.splitlines()[-3:], ["app-start-error", "rolling-back", "rolled-back"])
        self.assert_pair(OLD)
        self.assertNotEqual((self.current / "server.pid").read_text(), before)
        self.fail_mode.write_text("")
        self.run_installer("--apply-package", NEW, consent="apply\n", installed=True)
        self.assert_pair(NEW)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--fixture-process"]:
        pid, executable, *args = sys.argv[2:]
        run_process(pid, executable, args)
    else:
        unittest.main()
