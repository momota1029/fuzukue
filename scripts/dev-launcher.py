"""Per-user desktop integration, loaded only by the developer installer."""
import base64
import os
from pathlib import Path
import plistlib
import pwd
import re
import shlex
import shutil
import stat
import subprocess as sp
import tempfile

NAME = "fuzukue Dev"


def occupied(path):
    raise RuntimeError(f"Refusing to replace an unrelated launcher: {path}")


def linux_entry(launcher):
    data = Path(os.environ.get("XDG_DATA_HOME", ""))
    if not data.is_absolute():
        data = Path.home() / ".local/share"
    entry = data / "applications/fuzukue-dev.desktop"
    # Exec quoting is parsed after desktop-file string escapes and before
    # field-code expansion. No shell evaluates the resulting path.
    path = str(launcher)
    if "\n" in path or "\r" in path:
        raise RuntimeError("Desktop launcher paths cannot contain line breaks")
    escaped = "".join("\\" + c if c in '\\"$`' else c for c in path)
    escaped = escaped.replace("\\", "\\\\").replace("%", "%%")
    content = (f"[Desktop Entry]\nType=Application\nName={NAME}\n"
               f'Exec="{escaped}"\nTerminal=false\nCategories=Development;\n').encode()
    entry.parent.mkdir(parents=True, exist_ok=True)
    if entry.is_symlink():
        occupied(entry)
    if entry.exists():
        if not entry.is_file() or entry.read_bytes() != content:
            occupied(entry)
    else:
        with tempfile.TemporaryDirectory(dir=entry.parent) as tmp:
            staged = Path(tmp) / entry.name
            staged.write_bytes(content)
            staged.chmod(0o700)
            os.link(staged, entry)  # Atomic creation without replacing an existing file.
    return entry


def mac_bundle(launcher, icon):
    app = Path.home() / "Applications" / (NAME + ".app")
    metadata = {
        "CFBundleIdentifier": "com.fuzukue.developer",
        "CFBundleName": NAME,
        "CFBundleDisplayName": NAME,
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": "fuzukue-dev",
        "CFBundleVersion": "1",
    }
    resource = Path("Contents/Resources/fuzukue.icns")
    info = plistlib.dumps(dict(metadata, CFBundleIconFile=resource.name))
    entry = f"#!/bin/sh\nexec {shlex.quote(str(launcher))}"
    script = (entry + " --finder\n").encode()
    plist = Path("Contents/Info.plist")
    executable = Path("Contents/MacOS/fuzukue-dev")

    def owned(path):
        try:
            item = path.lstat()
        except FileNotFoundError:
            occupied(app)
        if item.st_uid != os.getuid():
            occupied(app)
        return item

    def check_directory(path):
        if not stat.S_ISDIR(owned(path).st_mode):
            occupied(app)

    def recognized(relative, *expected):
        path = app / relative
        item = owned(path)
        if (not stat.S_ISREG(item.st_mode) or item.st_nlink != 1
                or item.st_size not in map(len, expected)):
            occupied(app)
        current = path.read_bytes()
        if current not in expected:
            occupied(app)
        return current

    if not os.path.lexists(app.parent):
        app.parent.mkdir(parents=True)
    check_directory(app.parent)
    installed = os.path.lexists(app)
    if installed:
        # Validate every component and both historical entries for this exact
        # profile before changing anything, including a missing resource.
        for directory in (app, app / "Contents", (app / executable).parent):
            check_directory(directory)
        old_info = recognized(plist, info, plistlib.dumps(metadata))
        old_script = recognized(executable, script, (entry + "\n").encode())
        if not os.access(app / executable, os.X_OK):
            occupied(app)
        if os.path.lexists((app / resource).parent):
            check_directory((app / resource).parent)
        has_icon = os.path.lexists(app / resource)
        if has_icon:
            recognized(resource, icon)
        if has_icon and old_info == info and old_script == script:
            return app

    with tempfile.TemporaryDirectory(dir=app.parent) as tmp:
        staged = Path(tmp) / app.name
        (staged / executable).parent.mkdir(parents=True)
        (staged / resource).parent.mkdir()
        (staged / resource).write_bytes(icon)
        (staged / executable).write_bytes(script)
        (staged / executable).chmod(0o700)
        (staged / plist).write_bytes(info)
        if not installed:
            staged.rename(app)
        else:
            # Publish the icon before the plist. An interrupted migration can
            # resume with either known script and the exact same icon.
            if not has_icon:
                (app / resource).parent.mkdir(exist_ok=True)
                os.link(staged / resource, app / resource)
            if old_script != script:
                (staged / executable).replace(app / executable)
            if old_info != info:
                (staged / plist).replace(app / plist)
            os.utime(app, follow_symlinks=False)
    return app


# Run in the Windows user's session. Use the Programs known folder even when
# redirected, and never edit an existing link to another target or distro.
WINDOWS = r"""
$ErrorActionPreference = 'Stop'
$programs = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
if (!$programs) { throw 'Cannot locate the per-user Start Menu' }
$path = Join-Path $programs 'fuzukue Dev.lnk'
$legacy = Join-Path $env:SystemRoot 'System32\wsl.exe'
$target = Join-Path $env:LOCALAPPDATA 'fuzukue-dev\fuzukue-dev.exe'
if (!(Test-Path -LiteralPath $target -PathType Leaf)) { throw 'Missing Dev launcher' }
$description = 'fuzukue Dev (WSL2)'
$shell = New-Object -ComObject WScript.Shell
if (!$launch -and !(Test-Path -LiteralPath $path)) {
    $tmp = Join-Path $programs (([guid]::NewGuid().ToString()) + '.lnk')
    try {
        $link = $shell.CreateShortcut($tmp)
        $link.TargetPath = $target
        $link.Arguments = $arguments
        $link.Description = $description
        $link.WorkingDirectory = $env:USERPROFILE
        $link.Save()
        [IO.File]::Move($tmp, $path)
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
    }
}
$item = Get-Item -LiteralPath $path -Force
if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link at $path" }
$link = $shell.CreateShortcut($path)
# Only migrate an exact shortcut from the old installer.
if (!$launch -and $link.TargetPath -eq $legacy -and $link.Arguments -ceq $arguments -and $link.Description -ceq $description) {
    $link.TargetPath = $target
    $link.Save()
    $link = $shell.CreateShortcut($path)
}
if ($link.TargetPath -ne $target -or $link.Arguments -cne $arguments -or $link.Description -ne $description) {
    throw "Refusing to replace an unrelated launcher at $path"
}
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
$desktop = Get-Process -Name explorer -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session }
if ($session -and $desktop -and [Environment]::UserInteractive) {
    if ($launch) { Start-Process -FilePath $path }
    'desktop'
} else {
    'headless'
}
"""


def windows_args(launcher):
    distro = os.environ.get("WSL_DISTRO_NAME", "")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", distro):
        raise RuntimeError("Select a WSL2 distribution with -Distro")
    try:
        user = pwd.getpwuid(os.getuid()).pw_name
    except KeyError as error:
        raise RuntimeError("Cannot identify the Linux user for the WSL2 shortcut") from error
    args = ["--distribution", distro, "--user", user, "--exec", str(launcher)]
    if any("\n" in arg or "\r" in arg for arg in args):
        raise RuntimeError("Invalid Dev launcher path")
    return args


def windows_command(launcher, launch):
    args = sp.list2cmdline(windows_args(launcher))
    script = "$arguments = '" + args.replace("'", "''") + "'\n"
    script += "$launch = " + ("$true" if launch else "$false") + "\n" + WINDOWS
    payload = base64.b64encode(script.encode("utf-16-le")).decode("ascii")
    return ["powershell.exe", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand", payload]


def register(platform, launcher, first_launch, *, mac_icon=None):
    """Return the desktop launch command. The installer runs it after unlocking."""
    remote = any(os.environ.get(k) for k in ("SSH_CONNECTION", "SSH_TTY", "CI"))
    interactive = first_launch and not remote
    if platform == "windows":
        state = sp.check_output(windows_command(launcher, False), text=True).strip()
        if state not in ("desktop", "headless"):
            raise RuntimeError("Could not confirm fuzukue Dev Start Menu shortcut")
        print("Start Menu: fuzukue Dev.lnk")
        if interactive and state == "desktop":
            return windows_command(launcher, True)
    elif platform == "darwin":
        app = mac_bundle(launcher, mac_icon)
        print(f"Application: {app}")
        if (interactive and shutil.which("launchctl") and shutil.which("open")
                and sp.run(["launchctl", "print", f"gui/{os.getuid()}"],
                           stdout=sp.DEVNULL, stderr=sp.DEVNULL).returncode == 0):
            return ["open", str(app)]
    else:
        entry = linux_entry(launcher)
        print(f"Application: {entry}")
        if interactive and (os.getenv("DISPLAY") or os.getenv("WAYLAND_DISPLAY")):
            if shutil.which("gio"):
                return ["gio", "launch", str(entry)]
            if shutil.which("gtk-launch"):
                return ["gtk-launch", entry.stem]
            return [str(launcher)]
    return None


def start(command, launcher):
    try:
        if command == [str(launcher)]:
            # Minimal Linux desktops can lack both menu launch utilities.
            with (launcher.parent / "launcher.log").open("ab") as log:
                sp.Popen(command, stdin=sp.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        else:
            # A GUI child may inherit open pipes for the lifetime of the app.
            sp.run(command, check=True, stdin=sp.DEVNULL, stdout=sp.DEVNULL)
    except (OSError, sp.CalledProcessError) as error:
        print(f"Automatic launch failed ({type(error).__name__}). Use the manual launch command.")
