"""Offline installer run by Install.ps1 in the selected WSL2 distribution."""
import base64
import fcntl
import pwd
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

HEAD = Path("channels/dogfood/manifest.json")
FILES = {"toryo": ["toryo", "toryo-server"], "server": ["fuzukue-server", "fuzukue-git-watch"],
         "client": ["fuzukue-client"]}
SUPPORT = {"dogfood-windows.ps1", "fuzukue-launcher.exe", "fuzukue.ico"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def metadata(path):
    require(path.stat().st_size <= 1024 * 1024, f"Oversized metadata: {path}")
    return path.read_bytes()


def channel(feed, key):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    from cryptography.exceptions import InvalidSignature
    raw = metadata(feed / HEAD)
    envelope = json.loads(raw)
    payload = base64.b64decode(envelope["payload"], validate=True)
    try:
        Ed25519PublicKey.from_public_bytes(key).verify(
            base64.b64decode(envelope["signature"], validate=True), payload)
    except InvalidSignature:
        raise ValueError("Invalid dogfood signature") from None
    data = json.loads(payload)
    require(data["schema"] == 1 and data["name"] == "dogfood"
            and type(data["sequence"]) is int and 0 < data["sequence"] < 2**64
            and re.fullmatch("[a-f0-9]{40}([a-f0-9]{24})?", data["revision"]), "Bad channel")
    return raw, data


def verified_files(feed, key):
    """Yield only the signed Windows/Linux pair, never walk a publisher directory."""
    raw, offer = channel(feed, key)
    yield HEAD, raw
    yield from release_files(feed, offer)


def release_files(feed, offer):
    """Check the payload separately so offline assembly can validate before signing."""
    directory = Path("releases") / offer["revision"]
    manifest = directory / "manifest.json"
    data = metadata(feed / manifest)
    require(hashlib.sha256(data).hexdigest() == offer["manifest_sha256"], "Bad manifest digest")
    release = json.loads(data)
    protocol = release["protocol"]
    require(release["schema"] == 1 and release["revision"] == offer["revision"]
            and 0 < protocol["min"] <= protocol["current"] <= protocol["max"], "Bad release")
    yield manifest, data
    expected = {(os_name, role, name + suffix)
                for os_name, suffix in (("windows", ".exe"), ("linux", ""))
                for role, names in FILES.items() for name in names}
    for artifacts, required in (
        (release["artifacts"], expected),
        ([release["windows_launcher"]], {("windows", "server", "dogfood-windows.ps1")}),
        (release["windows_enrollment"], {("windows", "server", n) for n in SUPPORT if n.endswith((".ico", ".exe"))}),
    ):
        for item in artifacts:
            system, role, name = item["platform"]["os"], item["role"], item["file"]
            identity = (system, role, name)
            require(identity in required and item["platform"]["arch"] == "x64", "Unexpected artifact")
            required.remove(identity)
            path = directory / "artifacts" / role / (system + "-x64") / name
            source = feed / path
            require(source.is_file() and 0 < source.stat().st_size == item["size"] <= 2**31,
                    f"Missing or wrong size: {path}")
            data = source.read_bytes()
            require(hashlib.sha256(data).hexdigest() == item["sha256"], f"Bad digest: {path}")
            yield path, data
        require(not required, f"Missing release assets: {sorted(required)}")


def windows(path):
    return subprocess.check_output(["wslpath", "-w", str(path)], text=True).strip()


def initialize(root, feed, suffix):
    install = root / "update-install"
    arguments = [install, feed, root / "trusted-public-key"]
    if suffix:
        install.mkdir()  # wslpath may require an existing directory.
        arguments = list(map(windows, arguments))
    subprocess.run([root / "update-bootstrap" / ("toryo" + suffix), "update", "init",
                    *arguments, "dogfood"], check=True)


def check_state(root, key, offer, fresh):
    install = root / "update-install"
    state = json.loads(metadata(install / "state.json"))
    require((install / "trusted-public-key").read_bytes() == key and state["channel"] == "dogfood",
            "Existing trust or channel mismatch")
    require(state["sequence"] <= offer["sequence"], "Refusing downgrade")
    if fresh or state["sequence"] == offer["sequence"]:
        require(state["sequence"] == offer["sequence"] and state["channel_revision"] == offer["revision"]
                and state["channel_digest"] == offer["manifest_sha256"], "Inconsistent signed selection")


def stage_upgrade(staged, feed, key, offer):
    raw, current = channel(feed, key)
    incoming = (staged / HEAD).read_bytes()
    require(offer["sequence"] > current["sequence"] or incoming == raw, "Older or conflicting feed")
    release = Path("releases") / offer["revision"]
    if (feed / release).exists():
        # A previously staged revision may be offered again at a higher sequence.
        for path, data in verified_files(staged, key):
            if path != HEAD:
                require((feed / path).read_bytes() == data, f"Existing release differs: {path}")
    else:
        (staged / release).rename(feed / release)
    # Both updater locators point here. Leave activation and rollback to the launcher.
    (staged / HEAD).replace(feed / HEAD)


def installation_root(root):
    # Never adopt a classic server's state, or delete it on rollback. Keep the
    # normal validation for redirected, unknown and partial paired installs.
    alternate = root.with_name("fuzukue-v2")
    if root.is_symlink() or (root.exists() and not root.is_dir()):
        return root
    paired = ("bootstrap-v2", ".self-update-state", "update-install",
              "update-bootstrap", "trusted-public-key", "worker.lock", "github-v2.json")
    if any(os.path.lexists(root / name) for name in paired):
        return root
    classic = ("server-builds", "install/server", "secretaire", "workspaces.toml")
    records = ("*.sqlite*", "*/*.sqlite*", "*/thread-timeline.jsonl", "*/thread-sessions.json",
               "*/timeline.jsonl", "*/workspaces.toml")
    if (os.path.lexists(alternate) or any(os.path.lexists(root / name) for name in classic)
            or any(next(root.glob(pattern), None) for pattern in records)):
        return alternate
    return root


def install(kit, win, linux, profile, source, key, github=None):
    require(len(key) == 32, "Expected a 32-byte Ed25519 public key")
    feed = win / "update-feed"
    roots = (win, linux)
    existing = any(os.path.lexists(root) for root in roots)
    if existing:
        require(github is None, "GitHub installer requires a fresh installation")
        for root in roots:
            require(not root.is_symlink() and (root / "bootstrap-v2").is_file()
                    and (root / "bootstrap-v2").read_text() == "1", "Existing or partial installation preserved")
            require((root / "trusted-public-key").read_bytes() == key, "Existing trust mismatch")
        require(json.loads(metadata(win / "self-update.json")) == profile, "Installation profile differs")
        for path in (feed, feed / "releases", feed / "channels", feed / HEAD.parent):
            require(path.is_dir() and not path.is_symlink(), "Invalid local feed directory")
        for root, suffix in ((win, ".exe"), (linux, "")):
            require((root / "update-bootstrap" / ("toryo" + suffix)).is_file(), "Missing installed updater")
            locator = feed if not suffix else windows(feed)
            require((root / "update-install/update-feed-source").read_text() == str(locator),
                    "Installation uses another feed")
    with tempfile.TemporaryDirectory(dir=win.parent, prefix="fuzukue-stage-") as tmp:
        staged = Path(tmp) / "feed"
        for path, data in verified_files(source, key):
            destination = staged / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)
        _, offer = channel(staged, key)
        if existing:
            with (linux / "worker.lock").open("rb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                for root in roots:
                    check_state(root, key, offer, False)
                stage_upgrade(staged, feed, key, offer)
            print("Verified feed staged. Start Fuzukue to check for paired updates.")
            return
        created = []
        try:
            linux.parent.mkdir(parents=True, exist_ok=True)
            for root in roots:
                root.mkdir(mode=0o700)
                created.append(root)
                (root / "update-bootstrap").mkdir()
                (root / "workspace").mkdir()
                (root / "trusted-public-key").write_bytes(key)
            staged.rename(feed)
            assets = feed / "releases" / offer["revision"] / "artifacts"
            for root, system, suffix in ((linux, "linux-x64", ""), (win, "windows-x64", ".exe")):
                binary = "toryo" + suffix
                updater = root / "update-bootstrap" / binary
                shutil.copyfile(assets / "toryo" / system / binary, updater)
                # WSL interop also checks execute permission on metadata-enabled DrvFS.
                updater.chmod(0o700)
                initialize(root, feed, suffix)
                check_state(root, key, offer, True)
            server = win / "update-install" / "versions" / offer["revision"] / "server"
            shutil.copyfile(server / "fuzukue-launcher.exe", win / "update-bootstrap/fuzukue-launcher.exe")
            shutil.copyfile(server / "dogfood-windows.ps1", win / "managed-dogfood-windows.ps1")
            for name in ("start-self-update-windows.ps1", "self-update-state.ps1"):
                shutil.copyfile(kit / name, win / name)
            for name in ("dogfood-wsl.sh", "self-update-state.sh"):
                shutil.copyfile(kit / name, linux / "update-bootstrap" / name)
            for name in ("self-update-setup.lock", "self-update-session.lock", "session.lock"):
                (win / name).touch()
            if github:
                for name in ("github_v2.py", "bootstrap.py", "activate_v2.py"):
                    shutil.copyfile(kit / name, linux / "update-bootstrap" / name)
                (win / "github-distribution").touch()
                (linux / "github-v2.json").write_text(json.dumps(github))
            (linux / "worker.lock").touch()
            (linux / ".self-update-state").touch()
            (win / "self-update.json").write_text(json.dumps(profile))
            for root in roots:
                (root / "bootstrap-v2").write_text("1")
        except BaseException:
            for root in reversed(created):
                shutil.rmtree(root)
            raise
    print("Installed signed dogfood sequence", offer["sequence"])


def main():
    require(os.getuid() != 0 and platform.machine() == "x86_64" and "wsl2" in platform.release().lower(),
            "Use a non-root user in x86_64 WSL2")
    require(sys.version_info >= (3, 9), "Python 3.9 or newer is required")
    require(Path("/proc/sys/fs/binfmt_misc/WSLInterop").is_file() or os.getenv("WSL_INTEROP"),
            "Enable WSL Windows interop")
    for command in ("jq", "bash", "flock", "wslpath"):
        require(shutil.which(command), f"Missing WSL command: {command}")
    distro = os.environ["WSL_DISTRO_NAME"]
    user = pwd.getpwuid(os.getuid()).pw_name
    require(all(re.fullmatch("[A-Za-z0-9][A-Za-z0-9._-]*", name) for name in (user, distro))
            and Path.home() == Path("/home") / user, "Unsupported distro, username or home directory")
    linux = installation_root(Path.home() / ".local/state/fuzukue")
    for name in ("fuzukue-self-update", "fuzukue-dogfood", "fuzukue.wsl-root-migration"):
        require(not os.path.lexists(linux.parent / name), f"Existing WSL installation or migration: {name}")
    require(len(sys.argv) in (5, 7) and sys.argv[2] in ("fresh", "upgrade"), "Run Install.ps1")
    win = Path(subprocess.check_output(["wslpath", "-u", sys.argv[1]], text=True).strip())
    require(win.name in ("fuzukue", "fuzukue-v2") and win.is_absolute(), "Cannot locate Windows destination")
    require(os.path.lexists(win) == (sys.argv[2] == "upgrade"), "Installation changed during setup")
    profile = dict(distro=distro, user=user, state=str(linux), repository=str(linux / "workspace"),
                   windows_repository=sys.argv[1] + r"\workspace", port=49964, tailscale=False)
    os.umask(0o077)
    if len(sys.argv) == 7:
        require(sys.argv[2] == "fresh", "GitHub installer is for first installation only")
        kit = Path(__file__).resolve().parent
        sys.path.insert(0, str(kit))
        import github_v2
        with tempfile.TemporaryDirectory(dir=kit) as tmp:
            identity = github_v2.discover(Path(tmp), github_v2.WIN, sys.argv[5], sys.argv[4],
                                          requested=sys.argv[6])
            install(kit, win, linux, profile, Path(tmp) / "feed", bytes.fromhex(sys.argv[4]), identity)
        return
    source = Path(subprocess.check_output(["wslpath", "-u", sys.argv[3]], text=True).strip())
    install(Path(__file__).parent, win, linux, profile, source, bytes.fromhex(sys.argv[4]))


if __name__ == "__main__":
    try:
        main()
    except ImportError:
        sys.exit("Install Python 3 with python3-cryptography in WSL2.")
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        sys.exit(f"Bootstrap stopped: {error}")
