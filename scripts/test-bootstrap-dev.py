"""Offline POSIX PTY tests. Install pwsh on the test host for PowerShell coverage."""
import os
from pathlib import Path
import pty
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
CANON = "momota1029/fuzukue"
BASE = "https://github.com/"
PWSH = shutil.which("pwsh")
GIT = shutil.which("git")

FAKE_GH = r'''
import os, sys
args = sys.argv[1:]
with open(os.environ["LOG"], "a") as log:
    print(*args, file=log)
case = os.environ["CASE"]
if args[:2] == ["api", "user"]:
    if case == "login" and not os.path.exists(os.environ["AUTH"]):
        sys.exit(1)
    if case == "changed" and os.path.exists(os.environ["AUTH"]):
        print("bob")
    else:
        open(os.environ["AUTH"], "w").close()
        print("alice")
elif args[:2] == ["auth", "login"]:
    open(os.environ["AUTH"], "w").close()
elif "--paginate" in args:
    if case == "error":
        sys.exit(1)
    if case in ("reuse", "wrong", "login"):
        print("alice/fuzukue\ttrue")
    if case == "renamed":
        print("alice/fuzukue\tfalse")
        print("alice/personal\ttrue")
elif args[:4] == ["api", "-X", "POST", "repos/momota1029/fuzukue/forks"]:
    if case == "failed":
        sys.exit(1)
    print("alice/fuzukue")
elif args[0] == "api" and args[1] in ("repos/alice/fuzukue", "repos/alice/personal"):
    print("someone/else" if case == "wrong" else "momota1029/fuzukue")
else:
    sys.exit(2)
'''


class Shell(unittest.TestCase):
    windows = False

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="dev test ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dest = self.root / "work dir"
        self.seed = self.root / "seed"
        self.log = self.root / "gh.log"
        self.mark = self.root / "installed"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        # No real gh or WSL on PATH. Git permits only local file transport.
        self.env = dict(HOME=str(self.root), PATH=str(self.bin), TERM="dumb",
                        GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file",
                        LOG=str(self.log), AUTH=str(self.root / "auth"),
                        MARK=str(self.mark), CASE="reuse")
        for name in ("git", "sh", "mkdir"):
            (self.bin / name).symlink_to(shutil.which(name))
        self.fake("gh", "#!" + sys.executable + "\n" + FAKE_GH)
        self.fake("wsl.exe", """#!/bin/sh
if [ "$3" = --cd ]; then
    [ "$5" = --exec ] && [ "$6" = /bin/pwd ] && [ "$7" = -P ] || exit 1
    echo "$4"
    exit
fi
echo '* Ubuntu Running 2'
echo '  Test Running 2'
""")
        self.seed.mkdir()
        self.git(self.seed, "init", "-q")
        scripts = self.seed / "scripts"
        scripts.mkdir()
        # Append so a second handoff cannot hide the first. Model #143 only in the log.
        (scripts / "install-dev.sh").write_text("""\
[ "$#" = 2 ] && [ "$1" = --trusted-checkout ] && [ "$2" = "$(pwd -P)" ] || exit 98
echo "installer|$PWD" >> "$MARK"
[ "$CODE" = 0 ] || exit "$CODE"
echo mock-shortcut >> "$MARK"
echo mock-launch >> "$MARK"
""")
        (scripts / "install-dev.ps1").write_text("""\
param([string]$Distro, [string]$TrustedCheckout)
if ($TrustedCheckout -ne $PWD.Path -or $args.Count) { exit 98 }
"installer|$PWD|$Distro" | Add-Content $env:MARK
if ([int]$env:CODE -ne 0) { exit ([int]$env:CODE) }
'mock-shortcut' | Add-Content $env:MARK
'mock-launch' | Add-Content $env:MARK
""")
        self.git(self.seed, "add", ".")
        self.git(self.seed, "-c", "user.name=Test", "-c", "user.email=t@example.org",
                 "commit", "-qm", "stub")
        for slug in (CANON, "alice/fuzukue", "alice/personal"):
            self.git(self.seed, "config", "--global", "--add",
                     "url." + str(self.seed) + ".insteadOf", BASE + slug + ".git")

    def fake(self, name, body):
        path = self.bin / name
        path.write_text(body)
        path.chmod(0o755)

    def git(self, cwd, *args):
        return subprocess.check_output([GIT, *args], cwd=cwd, env=self.env, text=True).strip()

    def bootstrap(self, *answers, fork=False, success=True, case="reuse", code=0, tty=True,
                  distro="Test"):
        if self.windows:
            cmd = [PWSH, "-NoProfile", "-File", str(HERE / "bootstrap-dev.ps1")]
            if distro:
                cmd.extend(["-Distro", distro])
            if fork:
                cmd.append("-Fork")
        else:
            cmd = ["sh", "-c", (HERE / "bootstrap-dev.sh").read_text(), "bootstrap-dev"]
            if fork:
                cmd.append("--fork")
        data = ("\n".join(map(str, answers)) + "\n").encode()
        self.mark.unlink(missing_ok=True)
        self.log.unlink(missing_ok=True)
        master, slave = pty.openpty()
        try:
            if tty:
                os.write(master, data)
            result = subprocess.run(cmd, cwd=self.root, env=dict(self.env, CASE=case, CODE=str(code)),
                                    stdin=slave if tty else None, input=None if tty else data,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20)
        finally:
            os.close(master)
            os.close(slave)
        output = result.stdout.decode(errors="replace")
        if success:
            self.assertEqual(result.returncode, code, output)
            expected = [f"installer|{self.dest}" + (f"|{distro or 'Ubuntu'}" if self.windows else "")]
            if code == 0:
                expected.extend(["mock-shortcut", "mock-launch"])
            self.assertEqual(self.mark.read_text().splitlines(), expected, output)
        else:
            self.assertNotEqual(result.returncode, 0, output)
            self.assertFalse(self.mark.exists(), output)
        return self.log.read_text() if self.log.exists() else "", output

    def test_single_default_handoff_and_no_retry_on_failure(self):
        self.bootstrap(1, self.dest, distro="")
        self.bootstrap(3, self.dest, distro="", code=42)

    def test_canonical_rerun_and_dirty_checkout(self):
        (self.bin / "gh").unlink()
        self.bootstrap(1, self.dest)
        self.assertEqual(self.git(self.dest, "config", "remote.origin.url"), BASE + CANON + ".git")
        self.git(self.dest, "checkout", "-qb", "mine")
        self.git(self.dest, "remote", "add", "upstream", "keep")
        with (self.dest / "scripts/install-dev.sh").open("a") as f:
            f.write("# dirty\n")
        (self.dest / "untracked").write_text("keep")
        def snapshot():
            return [self.git(self.dest, *args) for args in
                    (["status", "--porcelain"], ["branch", "-v"], ["remote", "-v"], ["diff"])]
        before = snapshot()
        self.bootstrap(1, self.dest, success=False)
        self.bootstrap(3, self.dest, code=27)
        self.assertEqual(before, snapshot())
        self.assertEqual((self.dest / "untracked").read_text(), "keep")

    def test_reuse(self):
        log, _ = self.bootstrap(2, self.dest)
        self.assertNotIn("POST", log)
        self.assertIn("repos/alice/fuzukue", log)
        for remote, slug in (("origin", "alice/fuzukue"), ("upstream", CANON)):
            self.assertEqual(self.git(self.dest, "config", f"remote.{remote}.url"), BASE + slug + ".git")
        (self.bin / "gh").unlink()
        self.bootstrap(3, self.dest)

    def test_login(self):
        log, _ = self.bootstrap(self.dest, "y", fork=True, case="login")
        self.assertIn("auth login", log)

    def test_renamed(self):
        log, _ = self.bootstrap(self.dest, fork=True, case="renamed")
        self.assertNotIn("POST", log)
        self.assertEqual(self.git(self.dest, "config", "remote.origin.url"), BASE + "alice/personal.git")

    def test_account_changed(self):
        log, _ = self.bootstrap(self.dest, "yes", fork=True, case="changed", success=False)
        self.assertNotIn("POST", log)
        self.assertFalse(self.dest.exists())

    def test_failed_creation(self):
        log, _ = self.bootstrap(self.dest, "yes", fork=True, case="failed", success=False)
        self.assertEqual(log.count("POST"), 1)
        self.assertFalse(self.dest.exists())

    def test_create(self):
        log, output = self.bootstrap(self.dest, "yes", fork=True, case="new")
        self.assertEqual(log.count("POST"), 1)
        self.assertIn(BASE + "alice/fuzukue", output)
        self.assertIn("GitHub: alice", output)

    def test_no_creation(self):
        for case, answer in (("new", ""), ("new", "no"), ("wrong", "yes"), ("error", "yes")):
            log, _ = self.bootstrap(self.dest, answer, fork=True, case=case, success=False)
            self.assertNotIn("POST", log)
            self.assertFalse(self.dest.exists())
        log, _ = self.bootstrap(self.dest, "yes", fork=True, case="new", tty=False, success=False)
        self.assertFalse(log)
        self.dest.mkdir()
        log, _ = self.bootstrap(self.dest, "yes", fork=True, case="new", success=False)
        self.assertFalse(log)

    def test_missing_dependencies(self):
        (self.bin / "gh").unlink()
        self.bootstrap(self.dest, fork=True, success=False)
        (self.bin / "git").unlink()
        self.bootstrap(1, self.dest, success=False)

    def test_wrong_checkout_and_missing_installer(self):
        self.bootstrap(1, self.dest)
        self.bootstrap(3, self.dest / "scripts", success=False)
        self.git(self.dest, "remote", "set-url", "origin", "https://example.org/" + CANON)
        self.bootstrap(3, self.dest, success=False)
        self.git(self.dest, "remote", "set-url", "origin", "git@github.com:alice/fuzukue.git")
        self.bootstrap(3, self.dest, case="wrong", success=False)
        self.bootstrap(3, self.dest)
        for file in (self.dest / "scripts").glob("install-dev.*"):
            file.unlink()
        _, output = self.bootstrap(3, self.dest, success=False)
        self.assertIn("#140", output)


@unittest.skipUnless(PWSH, "pwsh unavailable")
class PowerShell(Shell):
    windows = True

    def test_wsl1(self):
        self.fake("wsl.exe", "#!/bin/sh\necho '* Test Running 1'\n")
        self.bootstrap(1, self.dest, success=False)
        self.assertFalse(self.dest.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
