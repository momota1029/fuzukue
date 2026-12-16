"""Interactive WSL handoff for #141 B. See docs/dev-history-import.md."""
import argparse
from contextlib import closing
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import tomllib

DB = "conversations.sqlite3"
DOGFOOD_V23 = "2bc2275e8fbc70761af070d4d9275f72d6f9ddd0"
PROFILES = {"self-update": "client-state", "native": "update-install/client-profile"}
PREFS = ("appearance.json", "right-pane-width.json", "fonts.json")
SOURCE = """threads archived events attachments memory shared global archived_memory drafts
unfinished_jobs pending_turn_prompts todos unfinished jobs retries prompts external_pending
subscriptions schedules sessions""".split()
SELECTED = "threads events attachments memory unmapped open done".split()


class Stop(Exception):
    pass


def require(ok, message):
    if not ok:
        raise Stop(message)


def present(path):
    try:
        path.lstat()
        return True
    except FileNotFoundError:
        return False


def directory(path):
    require(path.resolve(strict=True) == path and path.is_dir(), "unsafe directory")


def regular(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "unsafe file")


def digest(path):
    regular(path)
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def copy(src, dst):
    regular(src)
    with src.open("rb") as reader, dst.open("xb") as writer:
        shutil.copyfileobj(reader, writer)


# DrvFS can hide NTFS junctions. Check the same paths on Windows, without
# interpolating user paths in shell commands or following directory links.
WINDOWS = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
if (Get-Process | Where-Object { $_.ProcessName -match '^(fuzukue|toryo)(-|$)' }) { exit 20 }
$hosts = Get-CimInstance Win32_Process -Filter "Name='powershell.exe' OR Name='pwsh.exe'"
foreach ($p in $hosts) {
    if ($p.ProcessId -ne $PID -and $p.CommandLine -match '(dogfood|self-update)-windows\.ps1') {
        exit 21
    }
}
$local = [Environment]::GetFolderPath('LocalApplicationData')
function Check-Path($path) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { exit 22 }
}
for ($dir = [IO.DirectoryInfo]::new($local); $dir; $dir = $dir.Parent) { Check-Path $dir.FullName }
$root = Join-Path $local 'fuzukue'
Check-Path $root
Check-Path (Join-Path $local 'fuzukue-dev')
foreach ($name in 'server','update-install','client-state','update-install/client-profile','server/attachments') {
    $dir = Join-Path $root $name
    if (Test-Path -LiteralPath $dir) {
        Check-Path $dir
        foreach ($item in (Get-ChildItem -Force -LiteralPath $dir)) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 22 }
        }
    }
}
$local
"""


def quiet_windows():
    try:
        result = subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", WINDOWS],
                                capture_output=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        raise Stop("Windows inspection failure") from None
    if result.returncode:
        reasons = {20: "Windows writer", 21: "Windows supervisor", 22: "Windows reparse point"}
        raise Stop(reasons.get(result.returncode, "Windows inspection failure"))
    local = result.stdout.decode().strip()
    require(re.fullmatch(r"[A-Za-z]:\\[^\r\n]+", local), "Windows profile unavailable")
    return Path(subprocess.check_output(["wslpath", "-u", local], text=True).strip())


def quiet_linux(proc=Path("/proc")):
    for process in proc.iterdir():
        if process.name.isdecimal():
            try:
                name = (process / "comm").read_bytes().strip()
                if name in (b"bash", b"sh", b"dash"):
                    args = (process / "cmdline").read_bytes().split(b"\0")
                    require(not any(os.path.basename(a) in (b"dogfood-wsl.sh", b"self-update.sh",
                                                            b"setup-self-update-wsl.sh") for a in args),
                            "WSL supervisor")
            except (FileNotFoundError, ProcessLookupError):
                continue
            require(not re.match(rb"^(fuzukue|toryo|dogfood-wsl|self-update)([-.]|$)", name), "WSL writer")


def preflight(dev, desktop, profile_created=False):
    for root in dev, desktop:
        directory(root)
        for name in ("server", "toryo", "profile"):
            if profile_created and root == desktop and name == "profile":
                directory(root / name)
                continue
            require(not present(root / name), "existing Dev data")


def server_revision(root):
    # A reopened v23 and a v24 missing github_intake can both have marker 14.
    # Only the installed server revision can select v23 in that case.
    directory(root)
    install = root / "update-install"
    if not present(install):
        return None
    directory(install)
    path = install / "state.json"
    if not present(path):
        return None
    regular(path)
    state = json.loads(path.read_text(encoding="utf-8-sig"))
    require(state.get("transaction") is None, "Windows update in progress")
    return state["current"]["server"]["revision"]


def inputs(root, profile, workspace):
    directory(root)
    server = root / "server"
    directory(server)
    config = server / "config.toml"
    regular(config)
    routes = tomllib.loads(config.read_text(encoding="utf-8-sig"))["toryo"]
    by_name = {r.get("name", r.get("host")): r for r in routes}
    require(len(routes) == 2 and set(by_name) == {"wsl", "windows"}
            and workspace and by_name["wsl"]["project_workspace"] == workspace,
            "check wsl/windows and project_workspace")
    require(not present(server / (DB + "-journal")), "rollback journal present")
    files = {Path("server", DB): server / DB}
    wal = server / (DB + "-wal")
    if present(wal):
        files[Path("server", wal.name)] = wal
    attachments = server / "attachments"
    if present(attachments):
        directory(attachments)
        for path in attachments.iterdir():
            files[Path("server/attachments", path.name)] = path
    client = root / profile
    directory(client)
    for name in PREFS:
        if present(client / name):
            files[Path("client-state", name)] = client / name
    require(any(p.parent.name == "client-state" for p in files), "no display settings in chosen profile")
    return files


def manifest(root):
    directory(root)
    result = {}
    for path in root.iterdir():
        if stat.S_ISDIR(path.lstat().st_mode):
            result[path.name] = manifest(path)
        else:
            result[path.name] = digest(path)
    return result


def snapshot(source, backup, guard):
    files = source()
    before = {p: digest(src) for p, src in files.items()}
    backup.mkdir()
    for path, src in files.items():
        dst = backup / path
        dst.parent.mkdir(parents=True, exist_ok=True)
        copy(src, dst)
        require(digest(dst) == before[path], "backup mismatch")
    guard()
    require(before == {p: digest(src) for p, src in source().items()}, "input changed")
    return manifest(backup)


def scopes(home):
    # Keep SQLite shared memory and any recovery writes off the backup.
    with tempfile.TemporaryDirectory(dir=home.parent) as tmp:
        db = Path(tmp) / DB
        for name in (DB, DB + "-wal"):
            if present(home / name):
                copy(home / name, Path(tmp) / name)
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            conn.execute("PRAGMA trusted_schema=OFF")
            return dict(conn.execute("SELECT id, scope FROM memory_items"))


def verify_snapshot(source, backup, frozen):
    require(manifest(backup) == frozen, "backup changed")
    files = source()
    require({p.relative_to(backup) for p in backup.rglob("*") if p.is_file()} == files.keys(),
            "source inventory changed")
    for path, original in files.items():
        require(digest(original) == digest(backup / path), "original changed")


def inventory(output, staged, source_v23=False):
    fields = {}
    flags = {"wal", "staged", *PREFS}
    numbers = {"schema", "marker", "database_bytes", "wal_bytes", "excluded_events",
               "interrupted_closed", "verified_attachment_bytes", "pending_work"}
    numbers.update("source_" + name for name in SOURCE)
    numbers.update("selected_" + name for name in SELECTED)
    for token in output.split():
        key, _, value = token.partition("=")
        require(key not in fields, "duplicate inventory")
        if key in flags:
            require(value in ("true", "false"), "bad inventory flag")
            fields[key] = value == "true"
        else:
            require(key in numbers and re.fullmatch("[0-9]+", value), "bad inventory")
            fields[key] = int(value)
    require(fields.keys() == flags | numbers and fields.pop("staged") == staged
            and fields["pending_work"] == 0, "incomplete inventory or pending work")
    allowed = {(23, 23), (23, 14)} if source_v23 else {(23, 23), (24, 14), (24, 24), (25, 25)}
    require((fields["schema"], fields["marker"]) in allowed
            and (fields["schema"] != 23 or fields["source_subscriptions"] == 0),
            "unsupported source schema or subscriptions")
    require(fields["source_threads"] == fields["selected_threads"] > 0
            and fields["source_memory"] == fields["selected_memory"]
            and fields["source_events"] + fields["interrupted_closed"] == fields["selected_events"]
            and fields["source_todos"] == fields["selected_open"] + fields["selected_done"]
            and fields["source_attachments"] >= fields["selected_attachments"], "selection mismatch")
    return fields


def importer_inventory(result, mode, publish, source_v23=False):
    # Match the complete CLI diagnostic. Never echo arbitrary stdout or stderr.
    if result.returncode:
        for phase in (
            "source directory", "stage parent", "stage", "unsafe or existing stage",
            "scratch", "snapshot directory", "offline snapshot", "source identity or integrity",
            "source schema", "source tables", "source columns", "inventory", "server stage",
            "fresh schema", "display preferences",
            "records or workspace mapping", "events or referenced attachment",
            "destination validation", "source changed", "snapshot cleanup", "reserve new stage",
            "publish stage", "scratch cleanup",
        ):
            if result.stderr == f"Import stopped ({phase})\n".encode("ascii"):
                raise Stop(f"{mode} failed ({phase})")
        raise Stop(mode + " failed")
    try:
        return inventory(result.stdout.decode("ascii"), publish, source_v23)
    except (ValueError, Stop):
        raise Stop(mode + " invalid inventory") from None


def move_new(src, dst):
    # renameat2(RENAME_NOREPLACE) also refuses a racing empty directory.
    libc = ctypes.CDLL(None, use_errno=True)
    require(libc.renameat2(-100, os.fsencode(src), -100, os.fsencode(dst), 1) == 0,
            "no-replace server move failed")


def place(data, dev, desktop, expected, guard):
    guard()
    require(manifest(data) == expected, "stage changed")
    profile = desktop / "profile"
    profile.mkdir()
    print("Created Windows profile", flush=True)
    for name in expected["profile"]:
        copy(data / "profile" / name, profile / name)
    require(manifest(profile) == expected["profile"], "profile verification failed")
    guard(profile_created=True)
    move_new(data / "server", dev / "server")
    print("Placed WSL server", flush=True)
    require(manifest(dev / "server") == expected["server"]
            and manifest(profile) == expected["profile"], "placement verification failed")


def confirm(word):
    require(input(f"続行するには {word} を入力 > ") == word, "cancelled")


def handoff(tool, home, local, launcher, workspace, quiet):
    dev, desktop = home / ".fuzukue-dev", local / "fuzukue-dev"
    root = local / "fuzukue"
    profile = PROFILES[launcher]

    def guard(profile_created=False):
        quiet()
        preflight(dev, desktop, profile_created)

    guard()
    revision = server_revision(root) if launcher == "self-update" else None
    source_v23 = revision == DOGFOOD_V23

    def source():
        if launcher == "self-update":
            require(server_revision(root) == revision, "Windows server version changed")
        return inputs(root, profile, workspace)

    for candidate in PROFILES.values():
        path = root / candidate
        if present(path):
            directory(path)
            print(candidate, *(name for name in PREFS if present(path / name)))
    print("起動経路と使用中だった設定の場所を照合")
    confirm(profile)
    guard()
    run = Path(tempfile.mkdtemp(prefix="history-141-", dir=home))
    print("Private run:", run, flush=True)
    backup, stage = run / "backup", run / "stage"
    frozen = snapshot(source, backup, guard)
    try:
        old = scopes(backup / "server")
    except sqlite3.Error:
        raise Stop("source memory scope check failed") from None
    require("workspace:wsl" in old.values() and set(old.values()) <=
            {"global", "workspace:wsl", "workspace:windows"}, "unexpected memory scopes")
    mapped = {i: "workspace:developer" if s == "workspace:wsl" else s for i, s in old.items()}
    windows = list(old.values()).count("workspace:windows")
    print("wsl -> developer", list(old.values()).count("workspace:wsl"), "windows 保持", windows)

    def invoke(publish):
        guard()
        mode = "--import" if publish else "--dry-run"
        try:
            options = ["--source-v23"] if source_v23 else []
            result = subprocess.run([tool, mode, *options, backup, stage, "wsl"], capture_output=True)
        except OSError:
            raise Stop(mode + " could not start importer") from None
        fields = importer_inventory(result, mode, publish, source_v23)
        require(manifest(backup) == frozen and present(stage) == publish, "backup or stage mismatch")
        wal = backup / "server" / (DB + "-wal")
        require(fields["selected_unmapped"] == windows
                and fields["source_memory"] == len(old)
                and fields["database_bytes"] == (backup / "server" / DB).stat().st_size
                and fields["wal"] == present(wal)
                and fields["wal_bytes"] == (wal.stat().st_size if present(wal) else 0),
                "inventory mismatch")
        print(*(f"{key}={str(value).lower()}" for key, value in fields.items()),
              f"staged={str(publish).lower()}")
        return fields

    dry = invoke(False)
    confirm("wsl=developer,windows=windows")
    require(invoke(True) == dry, "dry-run and stage differ")
    data = stage / "data"
    expected = manifest(data)
    require(set(expected) == {"profile", "server"}
            and set(expected["profile"]) == {p for p in PREFS if dry[p]}
            and set(expected["server"]) == {DB, "attachments"}
            and len(expected["server"]["attachments"]) == dry["selected_attachments"]
            and sum(p.stat().st_size for p in (data / "server/attachments").iterdir())
            == dry["verified_attachment_bytes"]
            and scopes(data / "server") == mapped, "unexpected staged data")
    receipt = dict(profile=profile, inventory=dry, backup=frozen, data=expected)
    with (run / "verified.json").open("x") as out:
        json.dump(receipt, out)
    print("検証済み。配置先", dev / "server", desktop / "profile")
    confirm("PLACE")
    guard()
    verify_snapshot(source, backup, frozen)
    place(data, dev, desktop, expected, guard)
    print("Verified placement. Dev has not been started.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tool", type=Path)
    parser.add_argument("--launcher", choices=PROFILES, required=True)
    parser.add_argument("--wsl-workspace", required=True)
    args = parser.parse_args()
    os.umask(0o077)
    home = Path.home()
    directory(home)
    require(home.is_relative_to("/home") and home.stat().st_uid == os.getuid(), "use private WSL home")
    local = quiet_windows()
    directory(local)
    dev = home / ".fuzukue-dev"
    preflight(dev, local / "fuzukue-dev")
    regular(dev / "lock")
    with (dev / "lock").open("rb") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        state = json.loads((dev / "versions.json").read_text())
        require(state["desktop"] == str(local / "fuzukue-dev") and state["platform"] == "windows"
                and state["desktop_installed"] and state.get("pending") and not state.get("current")
                and state["checkout"] == str(Path(__file__).resolve().parents[1]),
                "expected first -NoLaunch installation from this checkout")

        def quiet():
            quiet_linux()
            require(quiet_windows() == local, "Windows profile changed")

        handoff(args.tool.resolve(strict=True), home, local, args.launcher, args.wsl_workspace, quiet)


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        # Never dump configuration, raw importer output or attachment names.
        reason = str(error) if isinstance(error, Stop) else type(error).__name__
        sys.exit(f"Stopped ({reason}). Do not launch Dev. Check docs/dev-history-import.md.")
