#!/bin/sh
# Read-only Dev diagnostics. Never start a service, query an account or dump logs.
set -eu
if ! command -v python3 >/dev/null 2>&1 || ! python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null; then
    echo 'python3 >= 3.11 missing (check PATH)'
    exit 1
fi
exec python3 -I -B - <<'PY'
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import subprocess
import sys
import tomllib

home = Path.home()
root = home / ".fuzukue-dev"
server = root / "server"
search = os.pathsep.join([p for p in os.get_exec_path() if os.path.isabs(p)] +
                         [str(home / ".cargo/bin"), str(home / ".local/bin"),
                          "/opt/homebrew/bin", "/usr/local/bin", "/Library/TeX/texbin"])


def document(path):
    if not path.exists():
        return {}
    try:
        data = path.read_bytes()
        obj = json.loads(data) if path.suffix == ".json" else tomllib.loads(data.decode())
        if isinstance(obj, dict):
            return obj
    except (OSError, ValueError, RecursionError):
        pass
    print(path.name, "unreadable")
    return {}


def quarantine(name, path):
    if not path.exists():
        status = "missing"
    elif sys.platform != "darwin":
        status = "n/a"
    else:
        try:
            # macOS Python lacks os.listxattr. List only names, never values.
            names = subprocess.check_output(["/usr/bin/xattr", path], timeout=5,
                                            stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            status = "yes" if b"com.apple.quarantine" in names.splitlines() else "no"
        except (OSError, subprocess.SubprocessError):
            status = "unknown"
    print(name, "quarantine=" + status)


def method_cli(slot, folder, version):
    integrated = version.get("method_cli") == "fuzukue-server"
    tool = "fuzukue-server" if integrated else "secretaire"
    name = slot + "/" + tool
    path = folder / tool
    hashes = version.get("hashes", {})
    try:
        if root.is_symlink() or folder.is_symlink() or path.is_symlink():
            status = "unsafe"
        elif (not isinstance(hashes, dict)
              or (integrated and "secretaire" in hashes)
              or (not integrated and version.get("method_cli", True) is not True)):
            status = "invalid record"
        elif integrated and os.path.lexists(folder / "secretaire"):
            status = "unexpected secretaire"
        elif ("method_cli" not in version and not path.exists()
              and hashes.keys() == {"toryo", "toryo-server", "fuzukue-server", "fuzukue-client"}):
            status = "legacy (not bundled)"
        elif not path.is_file():
            status = "missing"
        elif not path.stat().st_size or not os.access(path, os.X_OK):
            status = "not executable"
        else:
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            status = "verified" if digest == hashes.get(tool) else "hash mismatch"
            if not integrated:  # Standard server quarantine is reported above.
                quarantine(name, path)
    except OSError:
        status = "unreadable"
    print(name, status)


def tool(name):
    exe = shutil.which(name, path=search)
    if not exe:
        return "missing"
    if name not in ("git", "rustc", "cargo", "codex", "claude", "node"):
        return "found"
    try:
        # Do not run rustup in a checkout with a toolchain override.
        result = subprocess.run([exe, "--version"], cwd="/", timeout=5, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                env=dict(os.environ, PATH=search, RUSTUP_AUTO_INSTALL="0"))
        match = re.match(rb"(?:(?:git version|rustc|cargo|codex-cli) )?v?(\d{1,4}\.\d{1,4}\.\d{1,5})\b",
                         result.stdout)
        if result.returncode == 0 and match:
            return match[1].decode()
    except (OSError, subprocess.TimeoutExpired):
        pass
    return "version unknown"


def endpoint_status(endpoint):
    if not isinstance(endpoint, str) or not endpoint:
        print("Toryo socket=not configured")
        return
    length = len(os.fsencode(endpoint))
    print("socket bytes", length, "/ 103 (macOS)")
    path = Path(endpoint)
    if (not path.is_absolute() or not re.fullmatch(r"toryo-[A-Za-z0-9]{6}", path.parent.name)
            or path.name != "commands.sock"):
        print("Toryo socket=unrecognized (hidden)")
        return
    # Never print the user's home, a custom TMPDIR, or arbitrary config text.
    parent = "/tmp" if path.parent.parent == Path("/tmp") else "<temp>"
    print("socket", parent + "/" + path.parent.name + "/commands.sock")
    try:
        if (length > 103 or not path.is_socket() or path.is_symlink()
                or path.parent.is_symlink() or path.parent.stat().st_uid != os.getuid()
                or path.parent.stat().st_mode & 0o077):
            print("Toryo unavailable or stopped")
            return
        with socket.socket(socket.AF_UNIX) as probe:
            probe.settimeout(1)
            probe.connect(endpoint)
        print("Toryo listening (no authentication attempted)")
    except (OSError, ValueError):
        print("Toryo unreachable")


def report():
    print("macOS", platform.mac_ver()[0] or "n/a", platform.machine(), "Python", platform.python_version())
    for name in ("git", "curl", "rustc", "cargo", "cc", "c++", "xcode-select", "xcrun", "codesign",
                 "sandbox-exec", "codex", "claude", "node", "gh", "latexmk", "pdflatex", "lualatex"):
        print(name, tool(name))
    print("Model CLI: codex or claude required. gh is optional. Login not queried.")
    state = document(root / "versions.json")
    quarantine("Dev.app", home / "Applications/fuzukue Dev.app")
    quarantine("launcher", root / "fuzukue-dev")
    for slot in ("current", "pending"):
        version = state.get(slot)
        if not isinstance(version, dict):
            print(slot, "none")
            continue
        commit = version.get("commit")
        print(slot, commit[:12] if isinstance(commit, str) and re.fullmatch("[0-9a-f]{40}", commit) else "unknown")
        folder = version.get("id")
        if isinstance(folder, str) and re.fullmatch("[0-9a-f]{32}", folder):
            for name in ("fuzukue-client", "fuzukue-server", "toryo-server", "toryo"):
                quarantine(slot + "/" + name, root / folder / name)
            method_cli(slot, root / folder, version)
    config = document(server / "config.toml")
    adapter = config.get("desk", {}).get("adapter")
    print("desk CLI", adapter if adapter in ("codex", "claude") else "unspecified")
    saved = document(server / "chat-defaults.toml")
    mode = saved.get("default_permission_mode", config.get("default_permission_mode", "accept_edits"))
    print("new thread permission", mode if mode in ("confirm", "accept_edits", "plan", "auto", "allow_all") else "unknown")
    routes = config.get("toryo", [])
    route = next((r for r in routes if r.get("host") == "developer"), {})
    print("writable", route.get("writable") is True, "default project", bool(route.get("project_workspace")),
          "setup recorded", bool(state.get("mac_project")))
    endpoint_status(route.get("connection", {}).get("endpoint"))


try:
    report()
except (OSError, AttributeError, TypeError, ValueError, RuntimeError):
    sys.exit("Dev diagnostic incomplete (invalid profile or inaccessible files)")
PY
