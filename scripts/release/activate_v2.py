"""Launch-time transactions for installed GitHub builds. Never fetch a release here."""
import base64
import ctypes
import plistlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import github_v2 as gh
from github_v2 import require

CONFIG = "github-v2.json"
TRIAL = "github-trial.json"
READY = "github-ready.json"


def read(path):
    return json.loads(path.read_bytes())


def atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(data)
        tmp.flush()
        os.fsync(tmp.fileno())
    try:
        os.replace(tmp.name, path)
    finally:
        Path(tmp.name).unlink(missing_ok=True)


def save(path, data):
    atomic(path, json.dumps(data).encode())


def locked(path):
    lock = path.open("a")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return lock
    except BaseException:
        lock.close()
        raise


def candidate(base, profile, work, selected=None):
    config = read(base / CONFIG)
    cache = base / "github-staging"
    pending = read(cache / "pending.json")
    hint = read(profile / READY)
    directory = pending.pop("directory")
    require(re.fullmatch("verified-[a-z0-9_]+", directory), "Invalid candidate path")
    source = cache / directory
    require(not source.is_symlink() and not cache.is_symlink(), "Redirected candidate")
    tag, platform = pending["tag"], config["platform"]
    require(hint == dict(pending, installed=config["commit"])
            and all(pending[k] == config[k] for k in ("platform", "index", "feed"))
            and (selected is None or selected == str(pending["sequence"]))
            and gh.version(tag) > gh.version(config["tag"])
            and pending["sequence"] > config["sequence"]
            and pending["commit"] != config["commit"], "Stale or conflicting selection")
    raw = (source / gh.INDEX).read_bytes()
    release = gh.verify_index(raw, (source / gh.SIG).read_bytes(), tag, config["index"], config["feed"])
    require(hashlib.sha256(raw).hexdigest() == pending["manifest"]
            and all(pending[k] == release[k] for k in ("sequence", "commit")), "Candidate changed")
    name = gh.assets(tag)[platform]
    archive = work / name
    shutil.copyfile(source / name, archive)
    require(gh.digest(archive) == release["files"][name], "Damaged staged archive")
    gh.inspect_archive(archive, platform, release, work)
    return pending, archive


def finish(base, profile, success):
    journal = read(base / TRIAL)
    new = journal["new"]
    if success:
        save(base / CONFIG, new)
    else:
        save(base / "github-failed.json", new)
        save(base / CONFIG, journal["old"])
    (profile / READY).unlink(missing_ok=True)
    (base / TRIAL).unlink()


def windows(base, action, selected=None):
    """Called under the existing Windows supervisor lease, never by the downloader."""
    import bootstrap
    live = Path((base / "update-install/update-feed-source").read_text())
    profile = live.parent
    require(live.is_absolute() and live.name == "update-feed", "Unexpected feed")
    key = bytes.fromhex(read(base / CONFIG)["feed"])
    with locked(base / "github-activation.lock"):
        if action == "begin":
            require(not (base / TRIAL).exists(), "Recovery required")
            with locked(base / "worker.lock"), tempfile.TemporaryDirectory(dir=profile) as tmp:
                config = read(base / CONFIG)
                gh.installed_windows(base, live, config)
                require(config["platform"] == gh.WIN, "Wrong platform")
                new, _ = candidate(base, profile, Path(tmp), selected)
                staged = Path(tmp) / "feed"
                _, offer = bootstrap.channel(staged, key)
                for root in (base, profile):
                    state = read(root / "update-install/state.json")
                    require(state["sequence"] < new["sequence"], "Sequence already attempted")
                old = base64.b64encode((live / bootstrap.HEAD).read_bytes()).decode()
                save(base / TRIAL, dict(old=config, new=new, head=old))
                bootstrap.stage_upgrade(staged, live, key, offer)
                print(new["sequence"])
        elif (base / TRIAL).exists():
            journal = read(base / TRIAL)
            if action == "commit":
                require(str(journal["new"]["sequence"]) == selected, "Unexpected trial")
                gh.installed_windows(base, live, journal["new"])
                # Clearing startup is the durable health decision for the native pair.
                save(base / TRIAL, dict(journal, healthy=True))
                (profile / "update-startup.json").unlink()
                finish(base, profile, True)
            elif action == "recover":
                if journal.get("healthy") and not (profile / "update-startup.json").exists():
                    gh.installed_windows(base, live, journal["new"])
                    finish(base, profile, True)
                    return
                atomic(live / bootstrap.HEAD, base64.b64decode(journal["head"], validate=True))
                gh.installed_windows(base, live, journal["old"])
                finish(base, profile, False)
            else:
                raise ValueError("Unknown transaction action")
        elif action == "commit":
            raise ValueError("No pending transaction")


def idle(base, roles=("server", "toryo")):
    for role in roles:
        path = base / ("github-" + role + ".idle")
        try:
            pid = int(path.read_text())
            if pid <= 1 or not 0 <= time.time() - path.stat().st_mtime < 2:
                return False
            os.kill(pid, 0)
        except (OSError, ValueError):
            return False
    return True


def wait_until(predicate, seconds):
    end = time.monotonic() + seconds
    while not predicate():
        require(time.monotonic() < end, "Service transition timed out")
        time.sleep(0.2)


def exchange(app, other):
    # RENAME_SWAP leaves a launchable application even across a power failure.
    rename = ctypes.CDLL(None, use_errno=True).renamex_np
    if rename(os.fsencode(app), os.fsencode(other), 2):
        raise OSError(ctypes.get_errno(), "Cannot exchange application bundles")


class Mac:
    def __init__(self, base):
        self.base = base
        self.app = Path.home() / "Applications/fuzukue-v2.app"
        self.previous = self.app.with_name(".fuzukue-v2.previous.app")
        self.label = f"gui/{os.getuid()}/com.fuzukue.v2.server"
        self.bin = self.app / "Contents/MacOS"
        self.drain = base / "github-drain"

    def running(self):
        status = subprocess.check_output(["/bin/launchctl", "print", self.label], text=True, timeout=5)
        require(str(Path.home() / "Library/LaunchAgents/com.fuzukue.v2.server.plist") in status,
                "Unrecognized LaunchAgent")
        pid = re.search(r"(?m)^\s*pid = (\d+)$", status)
        if pid:
            return int(pid[1])
        require("state = not running" in status or "state = exited" in status, "Unknown job state")
        return None

    def stop(self):
        if self.running() is None:
            require(not (self.base / "github-service").exists(), "Unconfirmed service exit")
            return
        pid, worker, wrapper = map(int, (self.base / "github-service").read_text().split())
        require(wrapper == self.running() and idle(self.base)
                and int((self.base / "github-server.idle").read_text()) == pid
                and int((self.base / "github-toryo.idle").read_text()) == worker, "Service busy")
        (self.base / "github-stopped").unlink(missing_ok=True)
        self.drain.touch(exist_ok=False)
        try:
            wait_until(lambda: self.running() is None, 20)
            require((self.base / "github-stopped").is_file(), "Idle shutdown was not acknowledged")
        finally:
            self.drain.unlink(missing_ok=True)

    def start(self, config):
        if self.running() is None:
            subprocess.run(["/bin/launchctl", "kickstart", self.label], timeout=10, check=True)
        def healthy():
            if not self.running() or not (self.base / "github-service").is_file():
                return False
            try:
                pid, worker, wrapper = map(int, (self.base / "github-service").read_text().split())
                if self.running() != wrapper or pid <= 1 or worker <= 1:
                    return False
                os.kill(worker, 0)
                subprocess.run(["/usr/sbin/lsof", "-nP", "-a", "-p", str(pid),
                                "-iTCP@127.0.0.1:7878", "-sTCP:LISTEN"], check=True,
                               stdout=subprocess.DEVNULL, timeout=3)
                out = subprocess.check_output([self.bin / "fuzukue-client", "--v2-health",
                                               "127.0.0.1:7878"], text=True, timeout=6)
                return out.strip() == config["commit"]
            except (OSError, ValueError, subprocess.SubprocessError):
                return False
        wait_until(healthy, 40)

    def unpack(self, archive, work, new):
        bundle = work / "fuzukue.app"
        with tarfile.open(archive) as tar:
            for member in tar:
                if member.isfile():
                    dest = work / member.name
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    with dest.open("xb") as output:
                        shutil.copyfileobj(tar.extractfile(member), output)
                    dest.chmod(0o700 if member.mode & 0o111 else 0o600)
        for item in [bundle, *(bundle / "Contents/MacOS" / name for name in gh.BINARIES)]:
            subprocess.run(["/usr/bin/codesign", "--verify", "--strict", item], check=True, timeout=30)
            if item.name in gh.BINARIES[:-1]:
                require(subprocess.check_output([item, "--build-id"], text=True, timeout=10).strip()
                        == new["commit"], "Build ID mismatch")
        return bundle

    def recover(self):
        old = read(self.base / TRIAL)["old"]

        def revision(app):
            return plistlib.loads((app / "Contents/Info.plist").read_bytes())["FuzukueReleaseCommit"]
        if revision(self.app) != old["commit"]:
            require(revision(self.previous) == old["commit"], "Missing rollback bundle")
            subprocess.run(["/usr/bin/codesign", "--verify", "--strict", self.previous], check=True, timeout=30)
            self.stop()
            exchange(self.app, self.previous)
        atomic(self.base / "release", (old["tag"] + "\n").encode())
        self.start(old)
        finish(self.base, self.base, False)
        if self.previous.exists():
            shutil.rmtree(self.previous)

    def apply(self, selected=None, open_client=None):
        base = self.base
        if (base / TRIAL).exists():
            self.recover()
            return
        if not (base / READY).exists() or (base / "install.lock").exists():
            return
        old = read(base / CONFIG)
        require(old["platform"] in gh.MACS and not self.previous.exists(), "Conflicting installation")
        gh.installed_mac(base, old)
        if self.running() and not idle(base):
            return
        with tempfile.TemporaryDirectory(dir=self.app.parent) as tmp:
            new, archive = candidate(base, base, Path(tmp), selected)
            bundle = self.unpack(archive, Path(tmp), new)
            if self.running() and not idle(base):
                return
            save(base / TRIAL, dict(old=old, new=new))
            child = None
            try:
                self.stop()
                bundle.rename(self.previous)
                exchange(self.app, self.previous)
                self.start(new)
                if open_client:
                    ready = base / "github-client-ready"
                    ready.unlink(missing_ok=True)
                    child = open_client(FUZUKUE_CLIENT_UPDATE_READY=str(ready))

                    def connected():
                        require(child.poll() is None, "Updated client exited before connecting")
                        return ready.is_file() and ready.read_text() == new["commit"]

                    wait_until(connected, 45)
                atomic(base / "release", (new["tag"] + "\n").encode())
                finish(base, base, True)
            except Exception:
                # A user may be editing even when the acknowledgement was lost.
                if child is not None:
                    child.wait()
                self.recover()
                raise
            shutil.rmtree(self.previous, ignore_errors=True)
            return child

    def launch(self, args):
        base = self.base
        selected = None
        with locked(base / "github-client.lock") as lock:
            def open_client(**extra):
                return subprocess.Popen([self.bin / "fuzukue-client", *args], pass_fds=(lock.fileno(),),
                                        env=dict(os.environ, FUZUKUE_V2_PROFILE=str(base), **extra))

            while True:
                child = None
                request = base / "github-restart"
                request.unlink(missing_ok=True)
                try:
                    with locked(base / "github-activation.lock"):
                        child = self.apply(selected, open_client)
                except Exception as error:
                    print(f"Update deferred: {error}", file=sys.stderr)
                    if (base / TRIAL).exists():
                        raise
                if child is None:
                    child = open_client()
                if child.wait() or not request.is_file():
                    return
                selected = request.read_text().strip()


if __name__ == "__main__":
    os.umask(0o077)
    action, base, *args = sys.argv[1:]
    if action == "launch":
        Mac(Path(base)).launch(args)
    else:
        windows(Path(base), action, *args)
