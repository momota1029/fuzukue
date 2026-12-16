"""Per-user desktop integration, loaded only by the developer installer."""
import base64
import os
from pathlib import Path
import plistlib
import pwd
import re
import shlex
import shutil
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


def mac_bundle(launcher):
    app = Path.home() / "Applications" / (NAME + ".app")
    metadata = {
        "CFBundleIdentifier": "com.fuzukue.developer",
        "CFBundleName": NAME,
        "CFBundleDisplayName": NAME,
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": "fuzukue-dev",
        "CFBundleVersion": "1",
    }
    previous_info = plistlib.dumps(metadata)
    # Only this short-lived opener is an agent. The separate client owns the
    # GUI. Otherwise loginwindow can reap the supervisor when the opener exits.
    info = plistlib.dumps(dict(metadata, CFBundleVersion="2", LSUIElement=True))
    # LaunchServices may send subsequent opens to the existing bundle
    # process. This entry must exit even when the supervisor stays resident.
    command = f"#!/bin/sh\nexec {shlex.quote(str(launcher))}"
    legacy = ((command + "\n").encode(), (command + " --finder\n").encode())
    script = (command + " --open\n").encode()
    plist = Path("Contents/Info.plist")
    executable = Path("Contents/MacOS/fuzukue-dev")
    app.parent.mkdir(parents=True, exist_ok=True)
    if app.is_symlink():
        occupied(app)
    if app.exists():
        for relative, expected in ((plist, (info, previous_info)), (executable, (script, *legacy))):
            path = app / relative
            if (not path.is_file() or path.resolve() != app.parent.resolve() / app.name / relative
                    or path.read_bytes() not in expected):
                occupied(app)
        if not os.access(app / executable, os.X_OK):
            occupied(app)
        for relative, data, mode in ((executable, script, 0o700), (plist, info, 0o600)):
            if (app / relative).read_bytes() == data:
                continue
            with tempfile.TemporaryDirectory(dir=app.parent) as tmp:
                staged = Path(tmp) / relative.name
                staged.write_bytes(data)
                staged.chmod(mode)
                staged.replace(app / relative)
            os.utime(app, None)  # Let LaunchServices refresh cached bundle metadata.
    else:
        with tempfile.TemporaryDirectory(dir=app.parent) as tmp:
            staged = Path(tmp) / app.name
            (staged / executable).parent.mkdir(parents=True)
            (staged / plist).write_bytes(info)
            (staged / executable).write_bytes(script)
            (staged / executable).chmod(0o700)
            staged.rename(app)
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


def register(platform, launcher, first_launch):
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
        app = mac_bundle(launcher)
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
