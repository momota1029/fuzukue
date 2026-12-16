#!/usr/bin/env bash
# Disposable repositories and homes only. Fake build tools and desktop processes.
set -euo pipefail
cd "$(dirname "$0")/.."
# Exercise the interactive checkout handoff before testing the installer itself.
python3 -I -B scripts/test-bootstrap-dev.py
python3 -I -B scripts/test-dev-head.py
python3 -I -B scripts/test-dev-mac.py
python3 -I -B scripts/test-dev-resident.py
python3 -I -B - <<'PY'
import json
import os
from pathlib import Path
import runpy
import shlex
import subprocess as sp
import tempfile
from unittest.mock import patch

module = runpy.run_path("scripts/dev-self-build.py")
Developer = module["Developer"]
with tempfile.TemporaryDirectory() as tmp:
    base = Path(tmp).resolve()
    for k in list(os.environ):
        if k.startswith("GIT_"):
            del os.environ[k]
    os.environ.update(HOME=str(base), GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file",
                      GIT_AUTHOR_NAME="Test", GIT_COMMITTER_NAME="Test",
                      GIT_AUTHOR_EMAIL="test@example.invalid", GIT_COMMITTER_EMAIL="test@example.invalid")
    repo = base / "fork with spaces"
    source = base / "parent"

    def git(*args, cwd=repo):
        return sp.check_output(["git", "-C", cwd, *args], text=True).strip()

    def commit(name, text, cwd=repo):
        (cwd / name).write_text(text)
        git("add", name, cwd=cwd)
        git("commit", "-qm", text, cwd=cwd)
        return git("rev-parse", "HEAD", cwd=cwd)

    def refused(fn):
        try:
            fn()
        except (RuntimeError, sp.CalledProcessError):
            return
        raise AssertionError("unsafe action accepted")

    source.mkdir()
    git("init", "-q", "-b", "main", cwd=source)
    first = commit("file", "base", source)
    git("clone", "-q", source, repo, cwd=base)
    origin = "git@github.com:contributor/fuzukue.git"
    upstream = "https://github.com/momota1029/fuzukue.git"
    git("remote", "set-url", "origin", origin)
    git("remote", "add", "upstream", upstream)
    git("switch", "-qc", "topic")

    class Fixture(Developer):
        builds = 0
        fail = False
        expected_remote = "upstream"
        fetches = 0

        def git(self, *args):
            if args[0] == "fetch":
                assert args[5:] == (self.expected_remote, "refs/heads/main")
                self.fetches += 1
                # Keep Git's named-remote configuration and refspec behavior.
                # Only this command sees the disposable transport override.
                url = super().git("remote", "get-url", self.expected_remote)
                args = ("-c", f"url.{source.as_uri()}.insteadOf={url}", *args)
            return super().git(*args)

        def compile(self, src, dest, sha):
            assert sha == git("rev-parse", "HEAD", cwd=self.repo) and not (src / ".git").exists()
            assert (src / "file").read_text() == git("show", f"{sha}:file", cwd=self.repo)
            assert not (src / "ignored").exists()
            self.builds += 1
            for n in self.names:
                probe = ('[ "$*" != "research-harness method run --help" ] || '
                         '{ echo "--preview --approved-plan"; exit 0; }\n' if n == "fuzukue-server" else "")
                (dest / n).write_text(f"#!/bin/sh\n{probe}echo {sha}\n")
                (dest / n).chmod(0o700)
                if self.fail:
                    raise RuntimeError("simulated compile failure")

    root = base / "dev"
    official = base / "fuzukue"
    official.write_text("stable")
    dev = Fixture(repo, root, base / "desktop")
    assert dev.box.parent == base / "desktop" and dev.client.endswith(".exe")
    (repo / ".git/info").mkdir(exist_ok=True)
    (repo / ".git/info/exclude").write_text("ignored\n")
    (repo / "ignored").touch()
    dev.build()
    old = dev.state["pending"]
    assert old["commit"] == first
    dev.promote(old)
    assert dev.state["promotion"] == 1 and not dev.state["rollback"]
    dev.promote(old)
    assert dev.state["promotion"] == 1
    refused(lambda: dev.prepare_zno(update_only=True))  # legacy executable

    (repo / "dirty").touch()
    refused(dev.build)
    (repo / "dirty").unlink()
    (repo / "file").write_text("edit")
    refused(dev.build)
    git("add", "file")
    refused(dev.build)
    (repo / "file").write_text("base")
    git("add", "file")
    git("switch", "-q", "--detach")
    refused(dev.build)
    git("switch", "-q", "topic")
    with patch.object(dev, "git", wraps=dev.git) as calls:
        dev.inspect()
        assert sum("--git-path" in call.args for call in calls.call_args_list) == 1
    for flag in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD",
                 "rebase-merge", "rebase-apply", "BISECT_LOG", "sequencer", "index.lock"]:
        path = repo / ".git" / flag
        path.touch()
        refused(dev.build)
        path.unlink()

    def partial_paths(*args):
        return ".git/MERGE_HEAD" if "--git-path" in args else git(*args)

    with patch.object(dev, "git", side_effect=partial_paths):
        refused(dev.inspect)  # A partial response must not silently skip any guard.
    git("remote", "set-url", "upstream", "https://example.invalid/momota1029/fuzukue")
    refused(lambda: dev.build(True))
    git("remote", "set-url", "upstream", upstream)
    git("config", "url.file:///tmp/ineligible.insteadOf", "https://github.com/")
    refused(dev.build)
    git("config", "--unset", "url.file:///tmp/ineligible.insteadOf")
    assert dev.builds == 1
    dev.inspect()
    tip = commit("file", "fast", source)
    dev.build(True)
    new = dev.state["pending"]
    assert tip == new["commit"] and dev.state["current"] == old
    refused(lambda: dev.relay_current(new, None))
    dev.request("pending")
    assert dev.queued == new and dev.state["current"] == old
    dev.promote(new)
    assert dev.state["promotion"] == 2 and not dev.state["rollback"]
    dev.queued = None
    dev.request("previous")
    assert dev.queued == old
    dev.promote(old)
    assert dev.state["current"] == old and dev.state["previous"] == new
    assert dev.state["promotion"] == 3 and dev.state["rollback"]
    local = commit("local", "mine")
    dev.inspect()
    tip = commit("other", "theirs", source)
    dev.build(True)
    assert git("rev-parse", "HEAD^1") == local and git("rev-parse", "HEAD^2") == tip
    before = dev.record.read_bytes()
    dev.fail = True
    refused(dev.build)
    assert dev.record.read_bytes() == before
    dev.fail = False
    local = commit("file", "mine")
    dev.inspect()
    commit("file", "conflict", source)
    dev.build(True)
    assert dev.builds == 4 and dev.record.read_bytes() == before
    assert git("diff", "--name-only", "--diff-filter=U") == "file"
    assert git("branch", "--show-current") == "topic" and git("rev-parse", "HEAD") == local
    assert git("remote", "get-url", "origin") == origin
    assert official.read_text() == "stable"
    (dev.verify(new) / "toryo").write_text("corrupt")
    refused(lambda: dev.verify(new))
    assert dev.verify(old).parent == root
    # No Dev startup on an unsafe or malformed allowlist, even if the
    # user has inherited environment variables for a different installation.
    policy = dev.root / "zno-relay.json"
    policy.symlink_to(official)
    refused(lambda: dev.session(old))
    policy.unlink()
    policy.write_text("invalid")
    refused(lambda: dev.session(old))
    policy.write_text("{}")
    policy.chmod(0o666)
    refused(lambda: dev.session(old))
    policy.unlink()
    assert not (dev.root / "server").exists() and official.read_text() == "stable"
    relay_path = dev.verify(old) / module["RELAY"]
    original_relay = relay_path.read_bytes()
    relay_path.write_text("damaged")
    refused(dev.prepare_zno)
    relay_path.write_bytes(original_relay)
    # Both checkout shapes run the same build and integration code. Only the
    # network boundary is replaced by a local repository in Fixture.git.
    for remote in ("origin", "upstream"):
        path = base / f"ahead-{remote}"
        git("clone", "-q", source, path, cwd=base)
        url = "git@github.com:momota1029/fuzukue.git" if remote == "origin" else origin
        git("remote", "set-url", "origin", url, cwd=path)
        if remote == "upstream":
            git("remote", "add", "upstream", upstream, cwd=path)
        root141 = base / f"dev-{remote}"
        ahead = Fixture(path, root141, root141)
        ahead.expected_remote = remote
        ahead.inspect()
        assert ahead.source == f"{remote}/main"
        tracking = git("for-each-ref", "refs/remotes", cwd=path)
        sha = commit("local-only", "unpublished", path)
        assert git("rev-list", "--count", "origin/main..HEAD", cwd=path) == "1"
        config = (path / ".git/config").read_bytes()
        ahead.request("head")
        assert ahead.state["pending"]["commit"] == sha and ahead.fetches == 0
        assert json.loads((ahead.box / "status.json").read_text())["source"] == ahead.source
        assert not (path / ".git/FETCH_HEAD").exists()
        other = "origin" if remote == "upstream" else "upstream"
        ahead.request(f"sync:{other}/main")
        assert ahead.fetches == 0 and ahead.builds == 1
        upstream_sha = commit("next-" + remote, "canonical", source)
        ahead.request(f"sync:{remote}/main")
        assert ahead.fetches == 1 and ahead.builds == 2
        assert git("rev-parse", "HEAD^1", cwd=path) == sha
        assert git("rev-parse", "HEAD^2", cwd=path) == upstream_sha
        assert git("for-each-ref", "refs/remotes", cwd=path) == tracking
        assert (path / ".git/config").read_bytes() == config
        if remote == "origin":
            git("remote", "add", "upstream", upstream, cwd=path)
            assert ahead.inspect()[2] == "origin/main"
            git("remote", "remove", "upstream", cwd=path)
            git("config", "url.file:///invalid.insteadOf", "git@github.com:", cwd=path)
            refused(ahead.inspect)
            git("config", "--unset", "url.file:///invalid.insteadOf", cwd=path)
            ahead.inspect()
            git("remote", "set-url", "origin", "https://github.com/other/fuzukue", cwd=path)
            ahead.request("sync:origin/main")
            assert not ahead.source and ahead.fetches == 1
            git("remote", "set-url", "origin", url, cwd=path)
            git("remote", "set-url", "--add", "origin", upstream, cwd=path)
            refused(ahead.inspect)
        else:
            git("remote", "remove", "upstream", cwd=path)
            ahead.build()
            assert ahead.source is None and ahead.fetches == 1
            refused(lambda: ahead.build(True))
            assert ahead.fetches == 1
        print(f"#141 {remote}/main local-ahead HEAD, source validation, merge and tracking passed")

    # The production Cargo command builder runs against fake tools only.
    import sys
    tools = base / "tools"
    tools.mkdir()
    # Owner loss closes the supervisor pipe without needing the action loop
    # (which may be blocked building the next version).
    pipe_child = tools / "relay"
    pipe_child.write_text(f"""#!{sys.executable}
import json, sys
assert sys.argv[1:] == ['run'] and json.loads(sys.stdin.readline()) == {{'fixture': True}}
assert sys.stdin.read() == ''
""")
    pipe_child.chmod(0o700)
    with sp.Popen([sys.executable, "-c", "pass"]) as owner:
        relay = module["Relay"](pipe_child, {"fixture": True}, base / "relay.log", [owner])
        try:
            assert relay.proc.wait(timeout=5) == 0
        finally:
            relay.close()
    for tool in ("cargo", "cargo.exe", "codesign"):
        command = tools / tool
        command.write_text(f"""#!{sys.executable}
import os, sys
from pathlib import Path
if Path(sys.argv[0]).name == 'codesign':
    sys.exit(0)
assert '--locked' in sys.argv and '--release' in sys.argv
target = Path(sys.argv[sys.argv.index('--target-dir')+1]) / 'release'
shared = 'fuzukue-client' in sys.argv and not sys.argv[0].endswith('.exe')
assert (target / 'fuzukue-server').exists() == shared
target.mkdir(parents=True, exist_ok=shared)
for idx, arg in enumerate(sys.argv):
    if arg == '--bin':
        name = sys.argv[idx+1]
        if sys.argv[0].endswith('.exe'):
            assert os.environ['WSLENV'] == 'FUZUKUE_CLIENT_BUILD_ID/w'
            name += '.exe'
        binary = target / name
        binary.write_text(os.environ['FUZUKUE_CLIENT_BUILD_ID'])
        binary.chmod(0o700)
""")
        command.chmod(0o700)
    os.environ["PATH"] = str(tools) + os.pathsep + os.environ["PATH"]
    for platform in ("wsl", "macos"):
        install = base / platform
        builder = Developer(repo, install, install if platform == "macos" else base / "win")
        src, dest = install / "source", install / "bin"
        src.mkdir()
        dest.mkdir()
        builder.compile(src, dest, tip)
        assert all((dest / name).read_text() == tip for name in builder.names)

    # Exercise the actual supervisor loop with tiny local processes. The first
    # client requests a switch. The replacement exits before acknowledging it.
    import uuid
    supervisor = Fixture(repo, base / "mac", base / "mac")
    def bundle(commit, fail=False):
        folder = supervisor.root / uuid.uuid4().hex
        folder.mkdir()
        for name in supervisor.names:
            path = folder / name
            path.write_text(f"""#!{sys.executable}
import json, os, socket, stat, sys, time, tomllib
from pathlib import Path
name = Path(sys.argv[0]).name
root = Path(sys.argv[0]).parent.parent
if name == 'fuzukue-client':
    assert sys.argv[1] == '127.0.0.1:45678'
    assert Path(os.environ['FUZUKUE_CLIENT_STATE_DIR']) == root / 'profile'
    if {fail}:
        sys.exit(1)
    box = Path(os.environ['FUZUKUE_DEV_CONTROL'])
    (box / 'connected').write_text('{commit}')
    time.sleep(.3)
    if not (root / 'switched').exists():
        (root / 'switched').touch()
        (box / 'action').write_text('pending')
        for _ in range(100):
            if json.loads((box / 'status.json').read_text())['phase'] == 'close':
                break
            time.sleep(.05)
        else:
            sys.exit(2)
    else:
        (root / 'restored').touch()
    sys.exit(0)
if name == 'toryo-server':
    endpoint = root / 'fixture.sock'
    endpoint.unlink(missing_ok=True)
    if sys.platform == 'linux':
        os.mknod(endpoint, stat.S_IFSOCK | 0o600)
    else:
        listener = socket.socket(socket.AF_UNIX)
        os.chdir(root)
        try:
            listener.bind(endpoint.name)
        except PermissionError:
            endpoint.touch()
    print(endpoint, flush=True)
else:
    config = tomllib.loads((root / 'server/config.toml').read_text())
    assert config['port'] == 0 and config['toryo'][0]['connection']['endpoint'] == str(root / 'fixture.sock')
    print('fuzukue-server listening on 127.0.0.1:45678', flush=True)
for _ in range(500):
    if Path(os.environ['FUZUKUE_IDLE_SHUTDOWN_FILE']).exists():
        with (root / 'shutdown').open('a') as log:
            print(name, file=log)
        break
    time.sleep(.02)
""")
            path.chmod(0o700)
        return dict(id=folder.name, commit=commit,
                    hashes={n: module["digest"](folder / n) for n in supervisor.names})
    good, bad = bundle(first), bundle(tip, True)
    supervisor.publish(current=good, pending=bad)
    # Mac sandboxes can disallow bind even inside the temporary home.
    is_socket = Path.is_socket
    with patch.object(Path, "is_socket", lambda path: is_socket(path) or
                      (path == supervisor.root / "fixture.sock" and path.is_file())):
        supervisor.run(None)
    assert (supervisor.root / "restored").exists()
    assert supervisor.state["current"] == good and supervisor.state["next"] is None
    status = json.loads((supervisor.box / "status.json").read_text())
    assert status["phase"] == "error" and status["detail"].startswith(module["SWITCH_ERRORS"]["client"])
    assert first[:10] in status["detail"]
    assert (supervisor.root / "shutdown").read_text().splitlines() == ["fuzukue-server", "toryo-server"] * 3
    print("Developer Git, build, verification, isolation and rollback fixtures passed")

    # First installation uses the actual POSIX entry point in a clean fork.
    # Simulate system probes, Rust, signing and Windows interop in PATH only.
    import shutil
    import pty
    fork = base / "trusted fork"
    fork.mkdir()
    git("init", "-q", "-b", "work", cwd=fork)
    git("remote", "add", "origin", origin, cwd=fork)
    git("remote", "add", "upstream", upstream, cwd=fork)
    for file in ["scripts/dev-self-build.py", "scripts/dev-launcher.py", "scripts/dev-launcher.rs", "scripts/install-dev.sh", "scripts/install-dev.ps1",
                 "crates/fuzukue/src/client/developer.rs"]:
        (fork / file).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(file, fork / file)
    for name in ["Cargo.lock", "crates/fuzukue/Cargo.lock"]:
        (fork / name).touch()
    git("add", ".", cwd=fork)
    head = commit("tracked", "local", fork)
    original_git = shutil.which("git")
    def stub(name, body):
        path = tools / name
        path.write_text(f"#!{sys.executable}\nimport os, sys\nfrom pathlib import Path\n" + body)
        path.chmod(0o700)

    # The remote update protocol rechecks the checkout within a short
    # reservation. Avoid a Python interpreter startup for each Git probe.
    (tools / "git").write_text(f"""#!/bin/sh
set -eu
if [ "$1" = clone ]; then
    url=https://github.com/contributor/fuzukue.git
    [ "$#" = 5 ] && [ "$2" = --origin ] && [ "$3" = origin ] &&
        [ "$4" = "$url" ] && [ "$5" = "$CLONE_DEST" ] || exit 1
    set -- -c "url.$SEED.insteadOf=$url" "$@"
fi
for arg do
    case "$arg" in fetch|merge|push|pull|stash|reset|rebase) exit 1 ;; esac
done
exec {shlex.quote(original_git)} "$@"
""")
    (tools / "git").chmod(0o700)
    stub("gh", """
args = sys.argv[1:3]
if args == ["api", "user"]:
    print("contributor")
elif args == ["api", "--paginate"]:
    print("contributor/fuzukue\\ttrue")
elif args == ["api", "repos/contributor/fuzukue"]:
    print("momota1029/fuzukue")
else:
    sys.exit(2)
""")
    stub("wsl.exe", """
args = sys.argv[1:]
distro = ["--distribution", "Ubuntu-Fixture"]
checkout = os.environ["LINUX_PATH"]
if args == ["--list", "--verbose"]:
    print("* Other Running 2")
    print("  Ubuntu-Fixture Running 2")
elif args == distro + ["--cd", os.environ["HOST_PATH"], "--exec", "/bin/pwd", "-P"]:
    print(checkout)
else:
    assert args == distro + ["--exec", "/bin/sh", checkout + "/scripts/install-dev.sh",
                             "--trusted-checkout", checkout, "--windows-wsl2"], args
    os.execv("/bin/sh", args[3:])
""")
    stub("python3", """
import runpy, types
if sys.argv[1:3] == ['-I', '-c']:
    sys.exit(0)
sys.argv = sys.argv[2:]
if os.getenv("HANDOFF"):
    import json
    with (Path.home() / "handoffs").open("a") as log:
        print(json.dumps(sys.argv), file=log)
entry = runpy.run_path(sys.argv[0])
is_socket = Path.is_socket
Path.is_socket = lambda path: is_socket(path) or (
    path == Path.home() / ".fuzukue-dev/dev.sock" and path.is_file())
sys.platform = 'darwin' if os.environ['FAKE_OS'] == 'darwin' else 'linux'
if os.environ["FAKE_OS"] == "linux":
    os.uname = lambda: types.SimpleNamespace(release="6.12-linux", machine="x86_64")
if os.environ['FAKE_OS'] == 'windows':
    import pwd
    pwd.getpwuid = lambda uid: types.SimpleNamespace(pw_name="fixture-user")
    os.uname = lambda: types.SimpleNamespace(release='5.15-microsoft-standard-WSL2', machine='x86_64')
entry['main']()
""")
    for name in ["cc", "c++", "pkg-config", "xcrun", "rustc"]:
        stub(name, "sys.exit(0)")
    stub("rustc.exe", r"""
if "-vV" in sys.argv:
    print('host: x86_64-pc-windows-msvc')
else:
    code = Path("launcher.rs").read_text()
    assert 'windows_subsystem = "windows"' in code and 'creation_flags(CREATE_NO_WINDOW)' in code
    assert Path("entry.txt").read_text().startswith("--distribution\nUbuntu-Fixture\n")
    launcher = Path("fuzukue-dev.exe")
    launcher.write_text('''#!/bin/sh
if [ "$1" = "--cargo" ]; then
  exec cargo.exe build --locked --release --manifest-path crates/fuzukue/Cargo.toml --features dev-relay --bin fuzukue-client --bin fuzukue-dev-relay --target-dir dev-target
fi
test "$1" = "--relay" || exit 1
exe="./$2-fuzukue-dev-relay.exe"
shift 2
exec "$exe" "$@"
''')
    launcher.chmod(0o700)
""")
    # No GUI command is real. Check the selected artifact and lock ordering
    # at the point the installer hands off to the desktop.
    desktop_tool = r"""
import base64, fcntl, json, plistlib
home = Path.home()
root = home / ".fuzukue-dev"
launcher = root / "fuzukue-dev"
tool = Path(sys.argv[0]).name
if tool == "powershell.exe":
    if "-EncodedCommand" not in sys.argv:
        print(r"C:\Users\Test User\AppData\Local")
        sys.exit()
    script = base64.b64decode(sys.argv[-1]).decode("utf-16-le")
    assert "fuzukue-dev.exe" in script and "$link.TargetPath -eq $legacy" in script
    assert "SpecialFolder]::Programs" in script and "CreateShortcut" in script
    assert "fuzukue Dev.lnk" in script and "Start-Process -FilePath $path" in script
    assert "[IO.File]::Move" in script and "Refusing to replace" in script
    arguments = script.splitlines()[0]
    assert "--distribution Ubuntu-Fixture --user fixture-user" in arguments
    assert "--exec " + str(launcher) in arguments and "pending" not in arguments
    path = home / "Start Menu/Programs/fuzukue Dev.lnk"
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists() and path.read_text() != arguments:
        sys.exit(2)
    if "$launch = $false" in script:
        if not path.exists():
            path.write_text(arguments)
        print("headless" if os.getenv("MOCK_HEADLESS") else "desktop")
        sys.exit()
    assert "$launch = $true" in script and path.is_file()
elif tool == "launchctl":
    assert sys.argv[1] == "print" and sys.argv[2].startswith("gui/")
    sys.exit(int(bool(os.getenv("MOCK_HEADLESS"))))
elif tool == "open":
    path = home / "Applications/fuzukue Dev.app"
    assert sys.argv[1:] == [str(path)]
    plist = plistlib.loads((path / "Contents/Info.plist").read_bytes())
    assert plist["CFBundleName"] == "fuzukue Dev"
    executable = path / "Contents/MacOS" / plist["CFBundleExecutable"]
    assert os.access(executable, os.X_OK) and str(launcher) in executable.read_text()
    assert executable.read_text().endswith(" --open\n")
elif tool == "gio":
    path = Path(os.environ["XDG_DATA_HOME"]) / "applications/fuzukue-dev.desktop"
    assert sys.argv[1:] == ["launch", str(path)]
    assert "Name=fuzukue Dev" in path.read_text() and f'Exec="{launcher}"' in path.read_text()
else:
    raise AssertionError(tool)
assert not os.getenv("MOCK_HEADLESS")
assert json.loads((root / "versions.json").read_text())["desktop_installed"]
with (root / "lock").open() as lock:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
with (home / "opened").open("a") as log:
    print(path, file=log)
"""
    for tool in ["gio", "launchctl", "open", "powershell.exe"]:
        stub(tool, desktop_tool)
    stub("wslpath", "print(Path.home() / 'Windows Local')")
    stub("codesign", """
assert os.environ['FAKE_OS'] == 'darwin'
with (Path.home() / 'sign').open('a') as log:
    print(sys.argv[1], file=log)
""")
    # All launchers start the same simulated services. On first connection,
    # send the exact request used by the developer menu and wait for the build.
    stub("runtime", """
import socket, stat, time, json, tomllib, shutil, hashlib
name, sha, *args = sys.argv[1:]
home = Path.home()
root = home / '.fuzukue-dev'
policy = root / 'zno-relay.json'
active = root / 'active'
crash = root / 'crash-relay'
crashed = root / 'relay-crashed'
events = root / 'events'
def record(event):
    with events.open('a') as out:
        print(event, sha, file=out)
def fingerprint(instance):
    assert len(instance['secret']) == 32 and instance['device'] == json.loads(policy.read_text())
    return hashlib.sha256(bytes(instance['secret'])).hexdigest()
assert not any(key.startswith(('FUZUKUE_UPDATE_', 'FUZUKUE_DOGFOOD_', 'FUZUKUE_REMOTE_')) for key in os.environ)
if name == 'fuzukue-dev-relay':
    assert args == ['run'] and os.environ['WSLENV'] == ''
    assert not os.getenv('FUZUKUE_DEV_CONTROL') and not os.getenv('FUZUKUE_CLIENT_STATE_DIR')
    target = json.loads(sys.stdin.readline())
    assert (root / 'instance').read_text() == fingerprint(target['instance'])
    assert target['port'] == int((root / 'port').read_text()) and target['pin'] == [7]*32
    state = json.loads((root / 'versions.json').read_text())
    version = state['current']
    assert version['commit'] == sha and (state['pending'] is None or crashed.exists())
    assert target['current'] == dict(
        commit=sha, sha256=version['hashes']['fuzukue-client.exe'],
        size=(root / version['id'] / 'fuzukue-client.exe').stat().st_size,
        promotion=state['promotion'], rollback=state['rollback'])
    assert (root / 'connected').read_text() == sha and not active.exists()
    if os.getenv("CRASH_RELAY") == "local" and crashed.exists() and not (root / "local-ready").exists():
        sys.exit(1)  # Keep the relay offline until the local candidate is ready.
    active.touch()
    record('relay-start')
    print("Dev relay ready fixture", flush=True)
    if os.getenv('CRASH_RELAY') and not crashed.exists():
        for _ in range(500):
            if crash.exists():
                active.unlink()
                crashed.touch()
                record('relay-crash')
                print("Error: Tailscale identity query timed out", file=sys.stderr)
                print("Caused by: deadline has elapsed", file=sys.stderr)
                sys.exit(1)
            time.sleep(.02)
        sys.exit(9)
    assert sys.stdin.read() == ''
    active.unlink()
    record('relay-end')
    sys.exit(0)
if name == 'fuzukue-client':
    assert args == ['127.0.0.1:45678']
    box = Path(os.environ['FUZUKUE_DEV_CONTROL'])
    desktop = home / 'Windows Local/fuzukue-dev' if os.environ['FAKE_OS'] == 'windows' else root
    assert box.parent == desktop and Path(os.environ['FUZUKUE_CLIENT_STATE_DIR']) == desktop / 'profile'
    (root / 'connected').write_text(sha)
    (box / 'connected').write_text(sha)
    if policy.exists():
        for _ in range(200):
            if active.exists():
                break
            time.sleep(.02)
        else:
            sys.exit(7)
    for _ in range(300):
        status = json.loads((box / 'status.json').read_text())
        if status['phase'] == 'running':
            assert status['source'] == os.environ['EXPECTED_SOURCE']
            assert status['detail'] == sha
            if policy.exists():
                assert not status['ready']
            break
        time.sleep(.05)
    else:
        sys.exit(4)
    if os.getenv("CRASH_RELAY") == "local" and not (root / "local-ready").exists():
        crash.touch()
        for _ in range(200):
            if json.loads((box / "progress.json").read_text()).get("detail"):
                break
            time.sleep(.02)
        assert crashed.exists() and not active.exists()
        (box / "action").write_text("head")
        for _ in range(300):
            status = json.loads((box / "status.json").read_text())
            info = json.loads((box / "progress.json").read_text())
            assert status["phase"] != "error" and info["phase"] != "failed"
            if status["phase"] == "ready" and info["phase"] == "local" and info.get("detail"):
                assert not active.exists() and "Dev relay stopped" in info["detail"]
                (root / "local-ready").touch()
                (box / "action").write_text("pending")
                break
            time.sleep(.03)
        for _ in range(200):
            status = json.loads((box / "status.json").read_text())
            if status["phase"] == "close":
                assert json.loads((root / "versions.json").read_text())["next"] == "pending"
                sys.exit(0)
            time.sleep(.03)
        sys.exit(7)
    if os.getenv("REMOTE_HEAD"):
        def send(name, **data):
            temp = box / 'send.tmp'
            temp.write_text(json.dumps(data))
            temp.replace(box / (name + '.json'))
        sent = root / 'request'
        for _ in range(800):
            info = json.loads((box / 'progress.json').read_text())
            if info['completed']:
                assert info['completed'] == json.loads(sent.read_text())
                assert json.loads((root / 'versions.json').read_text())['current']['commit'] == sha
                (root / 'received').write_text(sha)
                sys.exit(0)
            if info['phase'] == 'idle' and not sent.exists():
                sent.write_text(json.dumps(info['ticket']))
                send('head', op='head', ticket=info['ticket'])
            elif info['phase'] in ('waiting', 'confirm', 'switching'):
                if os.getenv("CRASH_RELAY") and not (root / "saw-reason").exists():
                    crash.touch()
                    status = json.loads((box / "status.json").read_text())
                    if 'Tailscale identity query timed out' in info.get('detail', '') and status['detail'] == info['detail']:
                        (root / "saw-reason").touch()
                    time.sleep(.03)
                    continue
                if info.get('detail'):
                    time.sleep(.03)
                    continue
                vote = dict(op='check', ticket=info['ticket'], challenge=info['challenge'], hold='clear')
                send('host', **vote)
                if info['phase'] == 'switching':
                    assert not info['work']
                    send('host-quit', **vote)
                    sys.exit(0)
                send('peer' if info['phase'] == 'waiting' else 'grant', **vote)
            assert info['phase'] != 'failed', info
            time.sleep(.03)
        sys.exit(8)
    if not (home / 'built').exists():
        (box / 'action').write_text('head')
        for _ in range(300):
            if json.loads((box / 'status.json').read_text())['phase'] == 'ready':
                (home / 'built').write_text(sha)
                break
            time.sleep(.05)
        else:
            sys.exit(5)
    sys.exit(0)
if os.environ.get('CHECK_LOCAL_CLI'):
    for tool in ['codex', 'claude']:
        assert shutil.which(tool) == str(home / '.local/bin' / tool)
if name == 'toryo-server':
    endpoint = root / 'dev.sock'
    endpoint.unlink(missing_ok=True)
    if sys.platform == 'linux':
        os.mknod(endpoint, stat.S_IFSOCK | 0o600)
    else:
        sock = socket.socket(socket.AF_UNIX)
        os.chdir(root)
        try:
            sock.bind(endpoint.name)
        except PermissionError:
            endpoint.touch()
    print(endpoint, flush=True)
elif name == 'fuzukue-server':
    assert args == ['serve', '--home', str(root / 'server')]
    settings = tomllib.loads((root / 'server/config.toml').read_text())
    assert settings['port'] == 0 and settings['toryo'][0]['connection']['endpoint'] == str(root / 'dev.sock')
    print('fuzukue-server listening on 127.0.0.1:45678', flush=True)
    if policy.exists():
        assert os.environ['FUZUKUE_DEV_RELAY'] == '1' and not active.exists()
        instance = json.loads(sys.stdin.read())
        value = fingerprint(instance)
        previous = root / 'instance'
        assert not previous.exists() or previous.read_text() != value
        previous.write_text(value)
        port = root / 'port'
        port.write_text(str(1+int(port.read_text()) if port.exists() else 45679))
        print('Dev handoff', port.read_text(), json.dumps([7]*32, separators=(',',':')), flush=True)
        record('server-start')
    else:
        assert 'FUZUKUE_DEV_RELAY' not in os.environ
else:
    sys.exit(3)
for _ in range(1500):
    if os.getenv('REMOTE_HEAD'):
        probe = Path(os.environ['FUZUKUE_DEV_IDLE'])
        try:
            probe.with_suffix('.clear').write_text(probe.read_text())
        except FileNotFoundError:
            pass
    if Path(os.environ['FUZUKUE_IDLE_SHUTDOWN_FILE']).exists():
        if policy.exists() and name == 'fuzukue-server':
            assert not active.exists()
            record('server-end')
        break
    time.sleep(.02)
""")
    for name in ["cargo", "cargo.exe"]:
        stub(name, r"""
sha = os.environ['FUZUKUE_CLIENT_BUILD_ID']
assert Path('tracked').read_text() == os.environ['EXPECTED_TREE']
if os.getenv("HANDOFF"):
    assert Path("local-only").read_text() == os.environ["FAKE_OS"]
assert not Path('.git').exists()
assert '--locked' in sys.argv
if os.environ['FAKE_OS'] == 'linux':
    assert os.environ['RUST_FONTCONFIG_DLOPEN'] == '1'
if os.environ['FAKE_OS'] == 'darwin':
    assert os.environ['MACOSX_DEPLOYMENT_TARGET'] == '15.0'
windows = sys.argv[0].endswith('.exe')
assert windows == (os.environ['FAKE_OS'] == 'windows' and 'fuzukue-client' in sys.argv)
if windows:
    assert os.environ['WSLENV'] == 'FUZUKUE_CLIENT_BUILD_ID/w'
    assert 'dev-relay' in sys.argv and 'fuzukue-dev-relay' in sys.argv
    assert not Path("wsl-generated").exists()
elif os.environ['FAKE_OS'] == 'windows':
    assert 'fuzukue-server/dev-relay' in sys.argv
    Path("wsl-generated").touch()
with (Path.home() / 'builds').open('a') as log:
    print(sha, file=log)
target = Path(sys.argv[sys.argv.index('--target-dir')+1]) / 'release'
shared = 'fuzukue-client' in sys.argv and not windows
assert (target / 'fuzukue-server').exists() == shared
target.mkdir(parents=True, exist_ok=shared)
for i, arg in enumerate(sys.argv):
    if arg == '--bin':
        name = sys.argv[i+1]
        binary = target / (name + ('.exe' if windows else ''))
        assert name != 'secretaire'
        revision = 'mismatch' if name == os.environ.get('BAD_ID') else sha
        probe = 'if [ "$2" = --dev-update ]; then echo ' + revision + ' dev-client-v1; exit 0; fi\n'
        probe += 'if [ "$2" = --dev-head ]; then echo ' + revision + ' dev-head-v1; exit 0; fi\n'
        if name == 'fuzukue-server' and os.environ['FAKE_OS'] == 'darwin':
            assert os.environ['FUZUKUE_SERVER_BUILD_ID'] == sha
            probe += 'if [ "$*" = "research-harness method run --help" ]; then echo "--preview --approved-plan"; exit 0; fi\n'
        binary.write_text('#!/bin/sh\n' + probe + 'if [ "$1" = --build-id ]; then echo ' + revision +
                          '; else exec runtime ' + name + ' ' + sha + ' "$@"; fi\n')
        binary.chmod(0o700)
""")
    # Keep switch checks even on hosts where the PowerShell tests cannot run.
    ps = (fork / "scripts/install-dev.ps1").read_text()
    for fragment in ["$NoLaunch", "'--no-launch'", "SupportsShouldProcess", "$WhatIfPreference", "'--dry-run'", "'--rollback'",
                     "'--distribution', $Distro", "'--trusted-checkout', $TrustedCheckout",
                     "'--windows-wsl2'", "$LASTEXITCODE"]:
        assert fragment in ps

    def handoff(env, relative, tree, *, fresh=False, powershell=False):
        # The desktop mock records the actual launch request after lock release.
        kind = "pwsh" if powershell else "clone" if fresh else "existing"
        home = base / (kind + "-" + Path(env["HOME"]).name)
        home.mkdir()
        dest = home / "new fork" if fresh else fork
        host = dest
        command = ["/bin/sh", str(Path("scripts/bootstrap-dev.sh").resolve())]
        if powershell:
            # The Windows-visible path and the physical WSL path must differ.
            host = home / "Windows view"
            host.symlink_to(dest, target_is_directory=True)
            command = [shutil.which("pwsh"), "-NoProfile", "-File",
                       str(Path("scripts/bootstrap-dev.ps1").resolve()), "-Distro", "Ubuntu-Fixture"]
        child = dict(env, HOME=str(home), XDG_DATA_HOME=str(home / "XDG Data"),
                     HANDOFF="1", TERM="dumb", SEED=str(fork), CLONE_DEST=str(dest),
                     HOST_PATH=str(host), LINUX_PATH=str(dest))
        if powershell:
            child.update(OS="Windows_NT", PROCESSOR_ARCHITECTURE="AMD64",
                         POWERSHELL_TELEMETRY_OPTOUT="1")
        expected = [str(dest / "scripts/dev-self-build.py"), "--install",
                    "--trusted-checkout", str(dest)]
        if powershell:
            expected.append("--windows-wsl2")
        state = home / ".fuzukue-dev/versions.json"
        for count, mode in enumerate([2 if fresh else 3, 3], 1):
            master, slave = pty.openpty()
            try:
                os.write(master, f"{mode}\n{host}\n".encode())
                result = sp.run(command, cwd=home, env=child, stdin=slave, timeout=60,
                                capture_output=True, text=True)
            finally:
                os.close(master)
                os.close(slave)
            assert result.returncode == 0, result.stderr + result.stdout
            assert [json.loads(line) for line in (home / "handoffs").read_text().splitlines()] == [expected] * count
            assert (home / relative).exists()
            assert (home / "opened").read_text().splitlines() == [str(home / relative)]
            assert (home / "builds").read_text().splitlines() == [tree, tree]
            if count == 1:
                initial = json.loads(state.read_text())
                assert initial["checkout"] == str(dest) and initial["desktop_installed"]
                assert initial["pending"]["commit"] == tree and initial["next"] == "pending"
            else:
                assert json.loads(state.read_text()) == initial
        print(f"#142 -> #140 -> #143 {env['FAKE_OS']} {kind} {env['EXPECTED_SOURCE']}: "
              "one launch across two runs passed")

    for system, maintainer in [("linux", False), ("darwin", False), ("windows", False), ("windows", True)]:
        if maintainer:
            git("remote", "remove", "upstream", cwd=fork)
            git("remote", "set-url", "origin", upstream, cwd=fork)
        sync = "origin/main" if maintainer else "upstream/main"
        git("update-ref", "refs/remotes/origin/main", "HEAD^" if maintainer else "HEAD", cwd=fork)
        git("branch", "--set-upstream-to=origin/main", "work", cwd=fork)
        if not maintainer:
            commit("local-only", system, fork)
        assert git("rev-list", "--count", "origin/main..HEAD", cwd=fork) == "1"
        config = (fork / ".git/config").read_bytes()
        home = base / ("home-" + system + ("-maint" if maintainer else ""))
        home.mkdir()
        for other in ["fuzukue", "fuzukue-self-update", "labo"]:
            (home / other).write_text("untouched")
        env = dict(os.environ, HOME=str(home), FAKE_OS=system, EXPECTED_TREE="local", EXPECTED_SOURCE=sync)
        for key in ("CI", "SSH_CONNECTION", "SSH_TTY", "MOCK_HEADLESS"):
            env.pop(key, None)
        env.update(WSL_DISTRO_NAME="Ubuntu-Fixture", XDG_DATA_HOME=str(home / "XDG Data"),
                   DISPLAY=":fixture", WAYLAND_DISPLAY="")
        # The Mac installer records the directories of all three tools in
        # the launcher. Keep the host's CLI and Node paths out of that search.
        local_bin = home / ".local/bin"
        local_bin.mkdir(parents=True)
        for tool in ("codex", "claude", "node"):
            fake = local_bin / tool
            fake.write_text("#!/bin/sh\nexit 1\n")
            fake.chmod(0o700)
        env["PATH"] = str(local_bin) + os.pathsep + env["PATH"]
        relative = {"linux": "XDG Data/applications/fuzukue-dev.desktop",
                    "darwin": "Applications/fuzukue Dev.app",
                    "windows": "Start Menu/Programs/fuzukue Dev.lnk"}[system]
        shortcut = home / relative
        opened = home / "opened"
        cmd = ["/bin/sh", str(fork / "scripts/install-dev.sh"), "--trusted-checkout", str(fork)]
        if system == "windows":
            cmd.append("--windows-wsl2")
        def setup(*args, success=True):
            result = sp.run([*cmd, *args], env=env, capture_output=True, text=True)
            assert (result.returncode == 0) == success, result.stderr + result.stdout
            return result.stdout

        root = home / ".fuzukue-dev"
        record = root / "versions.json"
        launcher = root / "fuzukue-dev"
        builds = home / "builds"
        tree = git("rev-parse", "HEAD", cwd=fork)
        handoff(env, relative, tree)
        if system == "linux":
            handoff(env, relative, tree, fresh=True)
        if system == "windows" and not maintainer:
            if shutil.which("pwsh"):
                handoff(env, relative, tree, powershell=True)
            else:
                print("SKIP #142 -> #140 -> #143 PowerShell integration: pwsh unavailable")
        assert git("rev-parse", "HEAD", cwd=fork) == tree
        assert git("rev-list", "--count", "origin/main..HEAD", cwd=fork) == "1"
        assert (fork / ".git/config").read_bytes() == config
        preview = setup("--dry-run")
        assert tree in preview and f"{sync} → momota1029/fuzukue" in preview
        assert not root.exists() and not builds.exists() and not (home / "Windows Local").exists()
        assert not shortcut.exists() and not opened.exists()
        shortcut.parent.mkdir(parents=True, exist_ok=True)
        official_link = shortcut.with_name("fuzukue" + shortcut.suffix)
        official_link.write_text("official")
        env["BAD_ID"] = "toryo"
        setup(success=False)
        assert not shortcut.exists() and not opened.exists()
        del env["BAD_ID"]
        builds.unlink()
        # An unrelated file at the exact Dev location must survive untouched.
        shortcut.write_text("mine")
        setup(success=False)
        assert shortcut.read_text() == "mine" and not opened.exists()
        shortcut.unlink()
        (fork / "unsaved").touch()
        setup("--dry-run", success=False)
        (fork / "unsaved").unlink()
        setup()
        state = json.loads(record.read_text())
        assert opened.read_text().splitlines() == [str(shortcut)]
        assert shortcut.exists() and state["desktop_installed"]
        assert state["platform"] == system and state["checkout"] == str(fork)
        assert state["next"] == "pending" and state["pending"]["commit"] == tree
        assert len(state["pending"]["hashes"]) == (5 if system == "windows" else 4)
        assert "secretaire" not in state["pending"]["hashes"]
        assert state["pending"].get("method_cli") == ("fuzukue-server" if system == "darwin" else None)
        assert os.access(launcher, os.X_OK) and not (root / "server").exists()
        assert (home / "sign").exists() == (system == "darwin")
        assert (home / "Windows Local/fuzukue-dev").exists() == (system == "windows")
        # Reruns repair a missing shortcut without opening the app again.
        if shortcut.is_dir():
            shutil.rmtree(shortcut)
        else:
            shortcut.unlink()
        setup()
        assert shortcut.exists() and opened.read_text().splitlines() == [str(shortcut)]
        assert builds.read_text().splitlines() == [tree, tree]
        assert json.loads(record.read_text()) == state
        if system == "windows":
            # Same commit produced by the pre-relay supervisor is not reusable
            # for a new install, even though it remains a valid rollback.
            legacy = json.loads(record.read_text())
            del legacy["pending"]["hashes"][module["RELAY"]]
            record.write_text(json.dumps(legacy))
            assert "Build client, server and Toryo" in setup("--dry-run")
            record.write_text(json.dumps(state))

        # The desktop launch does not source a login shell.
        def launch():
            desktop_env = dict(env, PATH=str(tools) + os.pathsep + "/usr/bin:/bin", CHECK_LOCAL_CLI="1")
            proc = sp.run([launcher], env=desktop_env, capture_output=True, text=True, timeout=45)
            assert proc.returncode == 0, proc.stderr + proc.stdout + "".join(
                log.read_text() for log in root.glob("run-*/toryo.log"))
            return json.loads(record.read_text())

        state = launch()
        assert state["current"]["commit"] == tree and not state.get("next")
        assert (home / "built").read_text() == tree and builds.read_text().splitlines() == [tree] * 4
        assert not (root / "events").exists()
        if system == "windows":
            env.update(FUZUKUE_DOGFOOD_TAILSCALE_LISTEN="bad", FUZUKUE_REMOTE_ENROLLMENT="bad",
                       FUZUKUE_UPDATE_INSTALL="bad", FUZUKUE_UPDATE_FEED="bad")
            sp.run([launcher, "--prepare-zno-client"], env=env, check=True)
            dest, = (home / "Windows Local/fuzukue-dev").glob("zno-*")
            client, = (dest / "client").iterdir()
            assert client.name == "fuzukue-dev-client.exe"
            assert module["digest"](client) == state["current"]["hashes"]["fuzukue-client.exe"]
            assert module["digest"](dest / module["RELAY"]) == state["current"]["hashes"][module["RELAY"]]
            assert not (root / "events").exists() and json.loads(record.read_text()) == state
            (root / "zno-relay.json").write_text('{"peer":{"node":"fixture-ZnO"}}')
            (root / "zno-relay.json").chmod(0o600)
        previous_launcher = launcher.read_bytes()
        next_sha = commit("tracked", "update", fork)
        env.update(EXPECTED_TREE="update", BAD_ID="toryo")
        setup(success=False)
        assert json.loads(record.read_text()) == state and launcher.read_bytes() == previous_launcher
        del env["BAD_ID"]
        setup()
        candidate = json.loads(record.read_text())
        assert candidate["current"] == state["current"] and candidate["pending"]["commit"] == next_sha
        if system == "windows":
            # Even with a scheduled pending launch, export only the last good
            # client. No relay, invitation, profile or enrollment changes.
            result = sp.check_output([launcher, "--export-zno-update"], env=env, text=True)
            export, = set((home / "Windows Local/fuzukue-dev").glob("zno-*")) - {dest}
            image, = export.iterdir()
            assert image.name == module["REMOTE_CLIENT"]
            assert module["digest"](image) == candidate["current"]["hashes"]["fuzukue-client.exe"]
            assert f"$clientHash = '{module['digest'](image)}'" in result
            assert f"$commit = '{tree}'" in result and next_sha not in result
            assert json.loads(record.read_text()) == candidate and not (root / "events").exists()
        setup("--rollback", "--dry-run")
        assert json.loads(record.read_text()) == candidate
        setup("--rollback")
        assert json.loads(record.read_text())["next"] == "current"
        setup()
        if system == "windows":
            # Replay a local menu switch interrupted after "close". The new
            # launcher has no access to the old in-memory queue or mailbox.
            dev = Developer(fork, root, home / "Windows Local/fuzukue-dev")
            dev.publish(next=None)
            dev.request("pending")
            assert json.loads((dev.box / "status.json").read_text())["phase"] == "close"
            dev.lock.close()
        promoted = launch()
        assert promoted["current"] == candidate["pending"] and not promoted["rollback"]
        assert not promoted["pending"] and not promoted["next"]
        setup("--rollback")
        assert json.loads(record.read_text())["next"] == "previous"
        rolled_back = launch()
        assert rolled_back["current"]["commit"] == tree and rolled_back["rollback"]
        assert rolled_back["promotion"] == promoted["promotion"] + 1
        if system == "windows":
            assert (root / "events").read_text().splitlines() == [
                event + " " + version for version in [next_sha, tree]
                for event in ["server-start", "relay-start", "relay-end", "server-end"]]
            assert (root / "port").read_text() == "45680"
            assert not (root / "active").exists()
            if maintainer:
                env["CRASH_RELAY"] = "remote"
                env["REMOTE_HEAD"] = "1"
                updated = launch()
                assert (root / "saw-reason").exists()
                assert (root / "events").read_text().splitlines()[8:14] == [
                    event + " " + tree for event in ["server-start", "relay-start", "relay-crash",
                                                    "relay-start", "relay-end", "server-end"]]
                assert (root / "received").read_text() == next_sha
                assert updated["current"]["commit"] == next_sha
                assert updated["previous"] == rolled_back["current"] and not updated["pending"]
                assert updated["promotion"] == rolled_back["promotion"] + 1
                del env["REMOTE_HEAD"]
                print("Relay restart on same server, waiting reason, HEAD switch and receipt passed")
            else:
                env["CRASH_RELAY"] = "local"
                updated = launch()
                assert (root / "local-ready").exists()
                assert updated["current"]["commit"] == next_sha and not updated["pending"]
                print("Local HEAD build and switch with relay down passed")
            del env["CRASH_RELAY"]
            (root / "zno-relay.json").unlink()
            print("Dev client export, opt-in, fresh per-run handoff, switch and rollback teardown passed")
        assert git("rev-parse", "HEAD", cwd=fork) == next_sha and not git("status", "--porcelain", cwd=fork)
        assert (fork / ".git/config").read_bytes() == config
        assert all((home / n).read_text() == "untouched" for n in ["fuzukue", "fuzukue-self-update", "labo"])
        assert opened.read_text().splitlines() == [str(shortcut)]
        assert official_link.read_text() == "official"
        assert set(shortcut.parent.iterdir()) == {official_link, shortcut}
        for headless in (True, False):
            other_home = base / (home.name + ("-headless" if headless else "-manual"))
            other_home.mkdir()
            env.update(HOME=str(other_home), XDG_DATA_HOME=str(other_home / "XDG Data"),
                       DISPLAY="" if headless else ":fixture", MOCK_HEADLESS="1" if headless else "")
            instructions = setup(*([] if headless else ["--no-launch"]))
            assert "Manual launch" in instructions and str(other_home / ".fuzukue-dev/fuzukue-dev") in instructions
            assert (other_home / relative).exists() and not (other_home / "opened").exists()
            env.update(DISPLAY=":fixture", MOCK_HEADLESS="")
            setup()
            assert not (other_home / "opened").exists()
        print(f"#143 {system} mocked per-user shortcut, first launch, collision, failure, dry run, headless and rollback passed")
        commit("tracked", "local", fork)
        if system == "windows":
            print(f"#141 {sync} local-ahead WSL and Windows same snapshot and build IDs passed")
        print(f"#140 {system} offline first install, launcher, #138 build, dry run, rerun, ID failure and rollback passed")
PY
