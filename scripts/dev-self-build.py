"""Developer supervisor for a trusted checkout on macOS, Linux or inside WSL2."""
import argparse
from contextlib import contextmanager
import fcntl
from functools import partial
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import runpy
import shlex
import shutil
import signal
import stat
import subprocess as sp
import sys
import tempfile
import threading
import time
import uuid

CANONICAL = "momota1029/fuzukue"
SERVICES = ("toryo", "toryo-server", "fuzukue-server")
METHOD_CLI = "fuzukue-server"
LEGACY_CLI = "secretaire"
RELAY = "fuzukue-dev-relay.exe"
REMOTE_CLIENT = "fuzukue-dev-client.exe"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def save(path, data):
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf8")
    temp.replace(path)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def previous_version(state):
    # Older supervisors could save two builds of one commit. Their IDs
    # and hashes cannot tell us which different commit ran before them.
    previous = state.get("previous")
    if previous and previous["commit"] != (state.get("current") or {}).get("commit"):
        return previous


def private_file(path):
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o022 and info.st_nlink == 1,
            f"Expected a private Dev file: {path}")
    return True


def output(*args, **kw):
    return sp.check_output(args, text=True, **kw).rstrip("\n")


class MacLogin:
    """A RunAtLoad job for the next login. Never load or unload the running session."""

    def __init__(self, root):
        self.root = root
        self.launcher = root / "fuzukue-dev"
        profile = hashlib.sha256(os.fsencode(root)).hexdigest()
        label = f"com.fuzukue.developer.login.{profile}"
        self.path = Path.home() / "Library/LaunchAgents" / (label + ".plist")
        self.content = plistlib.dumps(dict(Label=label, RunAtLoad=True,
                                          ProgramArguments=[str(self.launcher), "--login"]))

        legacy = f"com.fuzukue.developer.resident.{profile}"
        self.legacy = self.path.with_name(legacy + ".plist")
        self.old_content = plistlib.dumps(dict(Label=legacy, RunAtLoad=True, LimitLoadToSessionType="Aqua",
                                              ProgramArguments=[str(self.launcher), "--background"]))

    @contextmanager
    def gate(self):
        # Serialize settings, duplicate opens and the last decision to release
        # the profile lock. Never hold this while starting or draining workers.
        path = self.root / "resident-settings.lock"
        with os.fdopen(os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600), "r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            yield

    def registered(self, path, content):
        require(path.parent.resolve() == path.parent, "Unsafe LaunchAgents directory")
        if not private_file(path):
            return False
        require(path.stat().st_size == len(content) and path.read_bytes() == content,
                f"Unrecognized Dev login item: {path}")
        return True

    def enabled(self):
        return self.registered(self.path, self.content)

    def publish(self):
        require(private_file(self.launcher) and os.access(self.launcher, os.X_OK),
                "Missing installed Dev launcher")
        self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        with tempfile.TemporaryDirectory(dir=self.path.parent) as tmp:
            staged = Path(tmp) / self.path.name
            staged.write_bytes(self.content)
            staged.chmod(0o600)
            os.link(staged, self.path)  # Never replace an existing login item.

    def migrate(self):
        # Only the old combined setting registered this exact login agent.
        # Keep its opt-in while moving to the independent login switch.
        with self.gate():
            if self.registered(self.legacy, self.old_content):
                registered = self.enabled()
                if not registered:
                    self.publish()
                try:
                    self.legacy.unlink()
                except OSError:
                    if not registered:
                        self.path.unlink()
                    raise

    def configure(self, enable, *, combined=False):
        with self.gate():
            registered = self.enabled()
            # Older clients and --resident explicitly change both settings.
            marker = self.root / "resident-server"
            before = combined and private_file(marker)
            if enable:
                if not registered:
                    self.publish()
                try:
                    if combined and not before:
                        marker.touch(mode=0o600, exist_ok=False)
                except OSError:
                    if not registered:
                        self.path.unlink()
                    raise
            else:
                if before:
                    marker.unlink()
                try:
                    if registered:
                        self.path.unlink()
                except OSError:
                    if before:
                        marker.touch(mode=0o600, exist_ok=False)
                    raise

    def desktop_open(self):
        require(private_file(self.launcher), "Missing Mac Dev launcher")
        # Do not keep the bundle executable alive as a non-GUI process. Each
        # Finder/Dock open can now reach the same profile's supervisor.
        log = self.root / "launcher.log"
        private_file(log)
        flags = os.O_WRONLY | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW
        with os.fdopen(os.open(log, flags, 0o600), "ab") as stream:
            sp.Popen([self.launcher], stdin=sp.DEVNULL, stdout=stream, stderr=stream,
                     cwd=self.root, start_new_session=True)


class ProfileBusy(RuntimeError):
    pass


class MacSession:
    """Only the profile lock owner can launch clients or drain its workers."""

    def __init__(self, root, box):
        self.root = root
        self.enabled = root / "resident-server"
        self.reopen = box / "open-resident-client"
        self.stop = box / "stop-resident"
        self.last_run = root / "mac-run"
        self.exiting = False

    def shutdown(self, *_):
        self.exiting = True

    def stopping(self):
        return self.exiting or self.stop.is_file()

    @staticmethod
    def mark(marker):
        if not private_file(marker):
            marker.touch(mode=0o600, exist_ok=False)

    def recover(self):
        # A killed supervisor releases the profile lock, but its children
        # may still own the database or the GUI. Never signal a recorded PID.
        if not private_file(self.last_run):
            return
        name = self.last_run.read_text()
        run = self.root / name
        require(re.fullmatch(r"run-[a-z0-9_]+", name) and run.resolve() == run, "Unsafe Mac Dev run")
        if run.is_dir():
            for process in ("fuzukue-client", "fuzukue-server", "toryo-server"):
                path = run / (process + ".lease")
                if not private_file(path):
                    continue
                with path.open("a") as lease:
                    try:
                        fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        require(process != "fuzukue-client", "Close the previous Dev client before reopening")
                        self.mark(run / (process + ".idle"))
                        # Orphaned descendants can also have inherited the
                        # descriptor. Fail closed instead of waiting forever.
                        deadline = time.monotonic() + 60
                        while True:
                            try:
                                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                                break
                            except BlockingIOError:
                                require(time.monotonic() < deadline,
                                        "Previous Mac Dev workers are draining. Retry after work finishes.")
                                time.sleep(.25)
            (run / "owner").unlink(missing_ok=True)
        self.last_run.unlink()

    def track(self, run):
        with tempfile.NamedTemporaryFile(dir=self.root, delete=False) as tmp:
            tmp.write(run.name.encode())
        Path(tmp.name).replace(self.last_run)

    def spawn(self, run, args, **kwargs):
        # A distinct inherited lease for each direct child. Unlike the main
        # profile lock this survives a crash of the Python supervisor.
        path = run / (args[0].name + ".lease")
        if args[0].name == "fuzukue-client":
            # The direct client has already been reaped. A tool it opened
            # may still hold its old file description.
            path.unlink(missing_ok=True)
        with path.open("x") as lease:
            fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return sp.Popen(args, pass_fds=(lease.fileno(),), **kwargs)

    @staticmethod
    def request(root, *, stop=False):
        # The lock advertises a per-supervisor mailbox, never a PID or endpoint.
        # A request for an old session cannot reach a new one or an installer.
        name = (root / "lock").read_text()
        require(re.fullmatch(r"control-[a-z0-9_]+", name), "Dev profile is busy")
        box = root / name
        require(box.is_dir() and not box.is_symlink(), "Dev session is no longer available")
        session = MacSession(root, box)
        session.mark(session.stop if stop else session.reopen)

    def wait_for_client(self, workers):
        # The server continues processing jobs (including approvals) while
        # draining. A new interactive launch can resume that same session.
        server, drain = workers[-1]
        while all(proc.poll() is None for proc, _ in workers):
            if self.exiting:
                return False
            if self.reopen.is_file():
                drain.unlink(missing_ok=True)
                if server.poll() is not None:
                    return False
                self.reopen.unlink()
                return True
            if not drain.exists() and (self.stop.is_file() or not private_file(self.enabled)):
                drain.touch()
            time.sleep(.25)
        return False


def mac_tools():
    # Finder doesn't read .zshrc. Keep only absolute tool directories, never
    # copy the installer's environment or shell startup files into the app.
    search = [p for p in os.get_exec_path() if os.path.isabs(p)]
    search.extend([str(Path.home() / ".local/bin"), "/opt/homebrew/bin", "/usr/local/bin"])
    return {name: Path(path) for name in ("codex", "claude", "node")
            if (path := shutil.which(name, path=os.pathsep.join(search)))}


def mac_adapter(tools):
    for name, args in [("codex", ["login", "status"]), ("claude", ["auth", "status"])]:
        if name in tools:
            try:
                # Login status can include account details. Only use the exit code.
                if sp.run([tools[name], *args], stdin=sp.DEVNULL, stdout=sp.DEVNULL,
                          stderr=sp.DEVNULL, timeout=10).returncode == 0:
                    return name
            except (OSError, sp.TimeoutExpired):
                pass
    print("ログインを確認できません。ターミナルで codex login または claude auth login を実行してください。")
    return "claude" if "claude" in tools and "codex" not in tools else "codex"


def open_mac_project(client, socket, key, workspace, repo):
    # Only reopen the exact offline project reviewed at install. There is no
    # approval operation here, even if the host or the runner policy changed.
    def owner(op, expected, **args):
        request = json.dumps(dict(op=op, workspace=workspace, **args))
        reply = json.loads(output(client, socket, key, "owner", input=request, timeout=30))
        require(reply["type"] == expected, "Toryo rejected " + op)
        return reply["value"]

    def project():
        info = owner("get_workspace", "workspace_info")
        settings = info["settings"]
        require(info["id"] == workspace and bytes(info["root"]) == os.fsencode(repo)
                and not settings["allow_network"] and not settings["allow_local_connections"],
                "Toryo project changed")
        return info["state"]

    state = project()
    for mode in ("ReadOnly", "Writable"):
        execution = owner("workspace_execution", "workspace_execution", mode=mode)
        policy = execution["policy"]
        require(policy["workspace"] == workspace and policy["mode"] == mode
                and not policy["unavailable"] and not policy["allow_network"]
                and not policy["allow_local_connections"]
                and (not execution["approval_required"] or execution["approved"]),
                "Toryo policy needs review")
    if state == "Closed":
        owner("open_workspace", "workspace", request="dev-open-" + uuid.uuid4().hex)
        state = project()
    require(state == "Open", "Toryo checkout could not be opened")


def server_config(socket, key, adapter="codex", workspace=None, *, mac=False):
    model = "sonnet" if adapter == "claude" else ("gpt-6.3-astra" if mac else "gpt-5")
    desk = f'[desk]\nadapter = "{adapter}"\n' if mac else ""
    worker = f'project_adapter = "{adapter}"\n' if mac else ""
    project = f'project_workspace = {json.dumps(workspace)}\n' if workspace else ""
    return (
        f'port = 0\n{desk}[models]\nfront = "{model}"\n'
        '[[toryo]]\nhost = "developer"\n'
        f'{project}{worker}project_model = "{model}"\nwritable = true\n'
        f'owner_key_file = {json.dumps(str(key), ensure_ascii=False)}\n[toryo.connection]\n'
        f'kind = "this_pc"\nendpoint = {json.dumps(socket, ensure_ascii=False)}\n')


def github(url):
    match = re.fullmatch(r"(?:https://github\.com/|git@github\.com:|ssh://git@github\.com/)([\w.-]+/[\w.-]+?)(?:\.git)?/?", url)
    return match and match[1]


def bootstrap(proc, data):
    # Never persist the handoff key or expose it in argv or the environment.
    line = json.dumps(data, separators=(",", ":")).encode() + b"\n"
    require(len(line) <= 16384, "Dev relay configuration is too large")
    proc.stdin.write(line)
    proc.stdin.flush()


# Only fixed reasons cross the Dev control channel. Keep these in sync with
# enrollment::dev::control::Detail. Never copy exception text or log lines.
CHECKOUT = "Could not check the Dev checkout."
BUILD_ERRORS = {
    "services": "Server or Toryo build failed.",
    "client": "Windows client build failed.",
    "verify": "Dev build verification failed.",
}
CHANGED = "The Dev checkout changed during the update."
EXPIRED = "The Dev update request expired."
WORKER_STOPPED = "The Dev server or Toryo stopped."
UPDATE_FAILED = "Could not coordinate the Dev update."
IDENTITY_RETRY = "Tailscale identity query timed out. Retrying the check."
RELAY_RESTART = "Dev relay stopped. Restarting the relay."
RELAY_TIMEOUT = "Dev relay stopped: Tailscale identity query timed out. Restarting the relay."
RELAY_STOPPED = "Dev relay restart limit reached. Check Tailscale and reopen Dev on HNO3."
RELAY_UNAVAILABLE = "Could not verify or restart the Dev relay on HNO3."
ERROR_DETAILS = {CHECKOUT, *BUILD_ERRORS.values(), CHANGED, EXPIRED, WORKER_STOPPED,
                 UPDATE_FAILED, RELAY_STOPPED, RELAY_UNAVAILABLE}

# Local status only. The Windows launcher discards stderr, so keep a reason
# visible in the restored client's developer menu without exposing exceptions.
SWITCH_ERRORS = {
    "queue": "Could not save the Dev restart request.",
    "previous": "No different commit is available for rollback.",
    "verify": "Dev switch failed: build verification failed.",
    "toryo": "Dev switch failed: Toryo did not start. Check toryo.log.",
    "server": "Dev switch failed: the server did not start. Check server.log.",
    "client": "Dev switch failed: the client did not connect with the expected build ID.",
    "relay": "Dev switch failed: could not verify the Windows relay or its handoff.",
    "promote": "Dev switch failed: could not record the connected build.",
    "exit": "Dev switch cancelled: the client did not close normally.",
}


class Relay:
    BACKOFF = (1, 2, 4, 8, 16)

    def __init__(self, exe, target, log, owners, *, launcher=None, hashes=None):
        self.done = threading.Event()
        self.exe, self.launcher, self.target, self.log = exe, launcher, target, log
        self.hashes = hashes or {path: digest(path) for path in (exe, launcher) if path}
        self.proc = self.issue = None
        self.offset = 0
        self.start()
        # Builds can block the main supervisor loop for minutes. The guard
        # owns the process and its pipe, never the update or worker state.
        self.thread = threading.Thread(target=self.guard, args=(owners,))
        try:
            self.thread.start()
        except BaseException:
            self.stop()
            raise

    def start(self):
        try:
            exe = self.exe
            cmd = [self.launcher, "--relay", exe.name[:32], "run"] if self.launcher else [exe, "run"]
            with self.log.open("a") as stream:
                self.proc = sp.Popen(cmd, cwd=exe.parent, stdin=sp.PIPE,
                                     stdout=stream, stderr=stream, env=dict(os.environ, WSLENV=""))
            bootstrap(self.proc, self.target)
        except (OSError, RuntimeError) as error:
            self.stop()
            self.proc = None
            self.record(f"Dev relay launch failed ({type(error).__name__})")

    def record(self, message):
        print(message, file=sys.stderr, flush=True)
        with self.log.open("a") as stream:
            print(message, file=stream)

    def read_health(self):
        # Consume only complete, fixed relay markers, including the previous
        # binary's fatal timeout. Other diagnostics stay in the per-run log.
        with self.log.open("rb") as stream:
            stream.seek(self.offset)
            for line in stream:
                if not line.endswith(b"\n"):
                    break
                self.offset = stream.tell()
                if line.startswith(b"Dev relay local: Tailscale identity query timed out"):
                    self.issue = IDENTITY_RETRY
                elif line.startswith(b"Error: Tailscale identity query timed out"):
                    self.issue = RELAY_TIMEOUT
                elif line.startswith((b"Dev relay ready ", b"Dev relay local: Tailscale identity verified")):
                    self.issue = None

    def guard(self, owners):
        def running():
            return not self.done.is_set() and all(proc.poll() is None for proc in owners)

        attempts = 0
        try:
            while not self.done.wait(.2) and running():
                code = self.proc.poll() if self.proc else "launch failed"
                self.read_health()
                if code is None:
                    continue
                self.stop()
                # A crash bypasses the relay's normal grant cleanup. A new
                # connection must cast a fresh vote, even on the same ticket.
                (self.exe.parent / "grant.json").unlink(missing_ok=True)
                if attempts == len(self.BACKOFF):
                    self.issue = RELAY_STOPPED
                    self.record(f"Dev relay exit {code}. {self.issue}")
                    break
                delay = self.BACKOFF[attempts]
                attempts += 1
                self.issue = RELAY_TIMEOUT if self.issue in (IDENTITY_RETRY, RELAY_TIMEOUT) else RELAY_RESTART
                self.record(f"Dev relay exit {code}. {self.issue} Attempt {attempts} in {delay}s")
                deadline = time.monotonic() + delay
                while running() and time.monotonic() < deadline:
                    self.done.wait(.1)
                if not running():
                    break
                if any(path.resolve() != path or digest(path) != expected
                       for path, expected in self.hashes.items()):
                    self.issue = RELAY_UNAVAILABLE
                    self.record("Dev relay or launcher changed. Restart refused.")
                    break
                if running():
                    self.start()
        except OSError as error:
            self.issue = RELAY_UNAVAILABLE
            print(f"Dev relay supervision failed: {error}", file=sys.stderr, flush=True)
        finally:
            self.stop()

    def stop(self):
        if not self.proc:
            return
        try:
            self.proc.stdin.close()
        except BrokenPipeError:
            pass
        try:
            self.proc.wait(timeout=5)
        except sp.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()

    def close(self):
        self.done.set()
        self.thread.join()


def nonce():
    return list(os.urandom(16))


def mailbox(path, *, consume=False):
    try:
        meta = path.stat()
        if path.is_symlink() or meta.st_size > 1024:
            return {}
        if consume and abs(time.time() - meta.st_mtime) > 15:
            path.unlink()
            return {}
        value = json.loads(path.read_bytes())
        if consume:
            path.unlink()
        return value if isinstance(value, dict) else {}
    except (ValueError, OSError):
        return {}


class Update:
    """One session, one single-use offer. No remote input reaches request() or git()."""
    def __init__(self, dev, run, completed=None):
        self.dev = dev
        self.run = run
        self.box = dev.box
        self.probes = [run / (name + ".probe") for name in ("fuzukue-server", "toryo-server")]
        self.phase = "local" if dev.state.get("pending") else "idle"
        self.detail = self.relay_issue = None
        self.ticket = nonce()
        self.completed = completed
        self.waiting_since = time.monotonic()
        self.log = []
        self.compiled = self.errors = 0
        self.commit = None
        self.candidate = None
        self.work = True
        self.waiting_job = None
        self.probe = None
        self.finished = False
        self.reserved = None
        self.renew()
        self.show()

    def renew(self):
        self.challenge = nonce()
        self.since = time.monotonic()
        self.host = self.peer = "offline"

    def show(self, phase=None):
        if phase and phase != self.phase:
            self.phase = phase
            if phase not in self.log:
                self.log = (self.log + [phase])[-8:]
        detail = self.detail or self.relay_issue
        save(self.box / "progress.json", dict(
            phase=self.phase, ticket=self.ticket, challenge=self.challenge,
            host=self.host, peer=self.peer, work=self.work, completed=self.completed,
            commit=self.commit, log=self.log, compiled=self.compiled, errors=self.errors,
            **({"waiting_job": self.waiting_job} if self.waiting_job else {}),
            **({"detail": detail} if detail else {})))

    def release(self):
        for path in self.probes:
            path.unlink(missing_ok=True)
        self.probe = self.reserved = None
        self.work = True
        self.waiting_job = None

    def blocking_job(self):
        # Prefer the desk's job ID. Never forward instructions or log text.
        for path in self.probes:
            try:
                with path.with_suffix(".busy").open("rb") as report:
                    probe, _, job = report.read(128).decode("ascii").partition("\n")
            except (OSError, UnicodeError):
                continue
            if probe == self.probe and re.fullmatch(r"job-[0-9a-f]{32}|(?:agent|job)-[0-9a-f]{16}", job):
                return job

    def workers(self, now, reserve=False):
        # Nonces make old, missing, partial or stalled worker reports unsafe.
        if reserve and not self.reserved:
            self.reserved = now
            self.probe = None
            self.work = True
            self.waiting_job = None
        if self.probe:
            if all(path.with_suffix(".clear").is_file() and
                   path.with_suffix(".clear").read_text() == self.probe for path in self.probes):
                self.work = False
                self.waiting_job = None
                if reserve:
                    return
                self.probe = None
            else:
                job = self.blocking_job()
                if job or now - self.probe_time > 1:
                    self.waiting_job = job
                    self.work = True
                if now - self.probe_time > 1:
                    self.probe = None
        if not self.probe:
            self.probe_time = now
            self.probe = ("hold:" if reserve else "poll:") + uuid.uuid4().hex
            for path in self.probes:
                path.write_text(self.probe)

    def vote(self, name):
        value = mailbox(self.box / name)
        if (value.get("ticket") == self.ticket and value.get("challenge") == self.challenge
                and value.get("op") == "check" and value.get("hold") in
                ("clear", "window", "draft", "saving", "work", "offline")):
            return value["hold"]
        return "offline"

    def begin(self, request):
        if self.phase not in ("idle", "failed") or request != dict(op="head", ticket=self.ticket):
            return
        self.release()
        self.completed = self.commit = None
        self.detail = None
        self.compiled = self.errors = 0
        self.log = []
        self.renew()
        self.show("checking")
        dev = self.dev
        self.expected = dev.inspect()
        self.commit = dev.head
        dev.build(expected_head=self.expected)
        self.candidate = dev.state["pending"]
        folder = dev.verify(self.candidate)
        for name in (dev.client, RELAY):
            exe = dev.windows_copy(self.candidate, folder / name)
            require(dev.probe(exe, "--dev-head") == self.commit + " dev-head-v1"
                    and dev.probe(exe, "--dev-update") == self.commit + " dev-client-v1",
                    "Missing Dev update capability")
        self.waiting_since = time.monotonic()
        self.retry()

    def retry(self):
        self.release()
        self.renew()
        self.show("waiting")

    def fail(self, detail):
        self.release()
        self.ticket = nonce()
        self.completed = self.candidate = None
        self.detail = detail if detail in ERROR_DETAILS else UPDATE_FAILED
        self.renew()
        self.show("failed")
        self.dev.status("error", self.detail)

    def tick(self, relay_issue=None, workers_alive=True):
        now = time.monotonic()
        if self.finished:
            return
        if self.accepted():
            # GPUI may spend a little longer dropping its subscriptions.
            # The synchronous final decision was already made by the live UI.
            self.finished = True
            self.release()
            return
        if not workers_alive and self.phase not in ("failed", "local"):
            self.fail(WORKER_STOPPED)
            return
        if self.completed and now - self.waiting_since > 3600:
            # A receipt has no acknowledgement. Expiring it is not a failure.
            self.completed = None
            self.release()
            self.show()
        if self.phase in ("waiting", "confirm", "switching") or self.completed:
            if relay_issue in (RELAY_STOPPED, RELAY_UNAVAILABLE):
                self.fail(relay_issue)
                return
            if now - self.waiting_since > 3600:
                self.fail(EXPIRED)
                return
        if self.relay_issue != relay_issue:
            self.relay_issue = relay_issue
            if self.phase in ("waiting", "confirm", "switching"):
                # Invalidate votes and release admission locks immediately.
                self.retry()
                if relay_issue:
                    self.dev.status("waiting", relay_issue)
                else:
                    self.dev.status("ready", self.commit)
            elif self.completed:
                self.release()
                self.renew()
                self.show()
            else:
                self.show()
        if self.phase == "local" or relay_issue or not workers_alive:
            return
        if self.phase in ("idle", "failed"):
            request = mailbox(self.box / "head.json", consume=True)
            if request:
                self.begin(request)
                return
            if self.completed:
                if now - self.since > 3:
                    self.renew()
                self.host = self.vote("host.json")
                self.workers(now)
                self.show()
            return
        if now - self.since > 3 or (self.reserved and now - self.reserved > 1.1):
            self.retry()
            return
        self.host = self.vote("host.json")
        if self.phase == "waiting":
            self.peer = self.vote("peer.json")
            self.workers(now)
            if self.peer != "offline":
                self.waiting_since = now
            if not self.work and self.host == self.peer == "clear":
                self.dev.verify(self.candidate)
                require(self.dev.inspect() == self.expected, "Dev checkout changed")
                self.renew()
                self.show("confirm")
                return
        elif self.phase in ("confirm", "switching"):
            self.peer = self.vote("grant.json")
            if self.peer == "clear" and self.host == "clear":
                self.workers(now, reserve=True)
                if not self.work and self.phase == "confirm":
                    require(self.dev.inspect() == self.expected, "Dev checkout changed")
                    if time.monotonic() - self.reserved < .9 and self.vote("grant.json") == "clear":
                        self.show("switching")
                        return
            elif self.reserved:
                self.retry()
                return
            elif self.host not in ("clear", "offline") or self.vote("peer.json") != "offline":
                self.retry()
                return
        self.show()

    def accepted(self):
        # A window closed by hand, a crash or an old marker is never approval.
        return (self.phase == "switching" and self.vote("host-quit.json") == "clear"
                and self.candidate == self.dev.state.get("pending"))


class Developer:
    def __init__(self, checkout, root, desktop, *, dry_run=False):
        require(checkout.is_absolute() and checkout.resolve(strict=True) == checkout,
                "Specify the absolute physical path of the trusted checkout")
        self.repo, self.root, self.desktop = checkout, root, desktop
        self.windows = desktop != root
        self.platform = "windows" if self.windows else sys.platform
        self.client = "fuzukue-client" + (".exe" if self.windows else "")
        self.workspace_bins = SERVICES
        self.client_bins = (self.client, RELAY) if self.windows else (self.client,)
        self.names = self.workspace_bins + self.client_bins
        for path in {root, desktop}:
            require(path.resolve() == path and not path.is_relative_to(checkout)
                    and not checkout.is_relative_to(path), "Unsafe developer directory")
            if not dry_run:
                path.mkdir(parents=True, exist_ok=True, mode=0o700)
        if not dry_run:
            self.lock = (root / "lock").open("a")
            try:
                fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                self.lock.close()
                raise ProfileBusy("Close the developer edition and wait for active jobs to finish")
            if self.platform == "darwin":
                self.lock.truncate(0)
        self.record = root / "versions.json"
        self.state = json.loads(self.record.read_text()) if self.record.exists() else {}
        require(self.state.get("checkout", str(checkout)) == str(checkout), "Different trusted checkout")
        self.state["checkout"] = str(checkout)
        require(self.state.get("platform", self.platform) == self.platform, "Different developer platform")
        self.state["platform"] = self.platform
        if self.windows:
            require(self.state.get("desktop", str(desktop)) == str(desktop), "Different Windows profile")
            self.state["desktop"] = str(desktop)
        if not dry_run:
            self.box = Path(tempfile.mkdtemp(dir=desktop, prefix="control-"))
        self.mac = MacSession(root, self.box) if self.platform == "darwin" and not dry_run else None
        self.branch = "?"
        self.head = ""
        self.remote = None
        self.queued = None
        self.local_candidate = None
        self.update = None
        self.transition = None
        self.start_step = "verify"
        self.compiled = self.errors = 0
        self.step = ""
        self.launcher = None
        if self.windows and self.state.get("launcher_hash"):
            self.launcher = self.desktop / "fuzukue-dev.exe"
            require(self.launcher.resolve() == self.launcher and
                    digest(self.launcher) == self.state["launcher_hash"], "Dev launcher changed")

    def git(self, *args):
        return output("git", "-C", self.repo, *args)

    @property
    def source(self):
        return f"{self.remote}/main" if self.remote else None

    def sync_remote(self):
        # Validate both the stored URL and the URL Git would actually use.
        # Never infer a source from the current branch's tracking settings.
        names = self.git("remote").splitlines()
        require("origin" in names, "Missing origin / origin が未登録です")

        def project(name):
            urls = self.git("config", "-z", "--get-all", f"remote.{name}.url").split("\0")
            raw = urls[0]
            repo = github(raw)
            require(len(urls) == 2 and repo and self.git("remote", "get-url", "--all", name) == raw,
                    f"Unexpected {name} / リモート設定を確認してください")
            return repo.lower()

        origin = project("origin")
        if "upstream" in names:
            require(project("upstream") == CANONICAL,
                    "Unexpected upstream / 本家の URL を確認してください")
        if origin == CANONICAL:
            return "origin"
        return "upstream" if "upstream" in names else None

    def status(self, phase, detail=""):
        current = (self.state.get("current") or {}).get("commit", "")
        previous = (previous_version(self.state) or {}).get("commit", "")
        # The client also filters short IDs from legacy supervisors. Include
        # enough digits to distinguish commits with the same ten-digit prefix.
        digits = max(10, len(os.path.commonprefix([current, previous])) + 1)
        if self.update and self.update.phase not in ("idle", "failed", "local"):
            if phase in ("services", "client", "verify"):
                self.update.show(phase)
        if phase in ("services", "client", "verify"):
            self.step = phase
        if phase == "error":
            # Never expose command lines, credentials or filenames in Windows
            # diagnostics, even if an exception has no message.
            if self.windows and detail not in ERROR_DETAILS and detail not in SWITCH_ERRORS.values():
                detail = BUILD_ERRORS.get(self.step, CHECKOUT)
            elif not detail.strip():
                detail = UPDATE_FAILED
            elif detail in SWITCH_ERRORS.values():
                if re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", current):
                    detail += f" Current build: {current[:10]}."
        print(phase, detail, flush=True)
        save(self.box / "status.json", dict(
            checkout=str(self.repo), branch=self.branch, head=self.head, source=self.source, phase=phase,
            detail=detail[:500], compiled=self.compiled, errors=self.errors, step=self.step,
            ready=(self.state.get("pending") or {}).get("commit", "")[:10],
            previous=previous[:digits]))

    def inspect(self):
        self.remote = None
        require(self.repo.resolve(strict=True) == self.repo and
                self.git("rev-parse", "--show-toplevel") == str(self.repo), "Not a checkout root")
        self.branch = self.git("rev-parse", "--abbrev-ref", "HEAD")
        self.head = self.git("rev-parse", "HEAD")
        self.remote = self.sync_remote()
        require(self.branch != "HEAD" and self.git("symbolic-ref", "HEAD") == "refs/heads/" + self.branch,
                "Detached HEAD / ブランチに切り替えてください")
        # Ask Git once so linked worktrees still use their own operation markers.
        flags = ("MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD",
                 "rebase-merge", "rebase-apply", "BISECT_LOG", "sequencer", "index.lock")
        args = [arg for flag in flags for arg in ("--git-path", flag)]
        paths = self.git("rev-parse", *args).split("\n")
        require(len(paths) == len(flags) and all(paths), "Unexpected Git operation paths")
        for flag, path in zip(flags, paths, strict=True):
            require(not (self.repo / path).exists(), f"Git operation in progress / 操作中: {flag}")
        require(not self.git("status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"),
                "Dirty checkout / 変更や未追跡ファイルを整理してください")
        return self.branch, self.head, self.source

    def integrate(self, expected):
        require(self.remote, "No canonical sync source / 本家の取得元が未設定です")
        self.status("fetch")
        # Only FETCH_HEAD is needed. Leave remote-tracking refs and branch
        # configuration alone, even when a custom fetch refspec is configured.
        self.git("fetch", "--no-tags", "--no-recurse-submodules", "--refmap=", "--no-prune",
                 self.remote, "refs/heads/main")
        tip = self.git("rev-parse", "--verify", "FETCH_HEAD^{commit}")
        require(self.inspect() == expected, "Branch, HEAD or source changed")
        self.status("merge", tip)
        try:
            self.git("-c", "merge.autoStash=false", "-c", "rerere.enabled=false",
                     "merge", "--ff", "--no-edit", "--no-autostash", "--no-squash", "--commit", tip)
        except sp.CalledProcessError:
            paths = self.git("-c", "core.quotePath=false", "diff", "--name-only", "--diff-filter=U")
            if paths:
                self.status("conflict", paths.replace("\n", " · "))
                return False
            raise
        branch, head, source = self.inspect()
        require(branch == expected[0] and source == expected[2], "Branch or source changed")
        for parent in (expected[1], tip):
            self.git("merge-base", "--is-ancestor", parent, head)
        return True

    def cargo(self, args, **kw):
        if not self.windows:
            return sp.check_call(args, **kw)
        # Never publish paths, source excerpts, URLs or arbitrary build-script
        # output. Count only Cargo events, even for a malicious diagnostic.
        with sp.Popen(args, stdout=sp.PIPE, stderr=sp.STDOUT, stdin=sp.DEVNULL, **kw) as proc:
            last = time.monotonic()
            for line in iter(lambda: proc.stdout.readline(8192), b""):
                if line.lstrip().startswith(b"Compiling "):
                    self.compiled += 1
                if line.startswith((b"error:", b"error[")):
                    self.errors += 1
                if self.update:
                    self.update.compiled, self.update.errors = self.compiled, self.errors
                if time.monotonic() - last > 1:
                    self.status(self.step, self.head)
                    last = time.monotonic()
            require(proc.wait() == 0, "Cargo build failed")

    def probe(self, exe, *flags):
        command = [exe]
        if self.launcher and exe.name.endswith("-" + RELAY):
            command = [self.launcher, "--relay", exe.name[:32]]
        return output(*command, "--build-id", *flags, cwd=exe.parent, timeout=30).strip()

    def compile(self, src, dest, sha):
        env = dict(os.environ, FUZUKUE_CLIENT_BUILD_ID=sha)
        if self.platform == "linux":
            env["RUST_FONTCONFIG_DLOPEN"] = "1"
        if self.platform == "darwin":
            env.setdefault("MACOSX_DEPLOYMENT_TARGET", "15.0")
            env["FUZUKUE_SERVER_BUILD_ID"] = sha
        # Transfer the pristine tracked tree locally before either Cargo build
        # can generate files. Windows never needs a second Git checkout.
        if self.windows:
            native = self.box / dest.name
            shutil.copytree(src, native, symlinks=True)
        self.status("services", sha)
        self.cargo(["cargo", "build", "--locked", "--release", "--target-dir", "dev-target",
                       "-p", "fuzukue-server", "-p", "toryo-core", "--bin", "fuzukue-server",
                       "--bin", "toryo-server", "--bin", "toryo",
                       *(["--features", "fuzukue-server/dev-relay"] if self.windows else [])], cwd=src, env=env)
        for name in self.workspace_bins:
            shutil.copy2(src / "dev-target/release" / name, dest / name)
        # Native builds share this export's target so Cargo can reuse compatible
        # dependencies. The entire export is discarded at the end of build().
        if self.windows:
            shutil.rmtree(src / "dev-target")
        self.status("client", sha)
        if self.windows:
            src = native
            env["WSLENV"] = "FUZUKUE_CLIENT_BUILD_ID/w"
        self.cargo([self.launcher, "--cargo"] if self.launcher else [
                       "cargo.exe" if self.windows else "cargo", "build", "--locked", "--release",
                       "--manifest-path", "crates/fuzukue/Cargo.toml", "--features",
                       "dev-relay" if self.windows else "fuzukue-client", "--bin", "fuzukue-client",
                       *(["--bin", "fuzukue-dev-relay"] if self.windows else []),
                       "--target-dir", "dev-target"], cwd=src, env=env)
        for name in self.client_bins:
            shutil.copy2(src / "dev-target/release" / name, dest / name)
            (dest / name).chmod(0o700)
        if self.windows:
            shutil.rmtree(src)
        elif self.platform == "darwin":
            for name in self.names:
                sp.check_call(["codesign", "--force", "--sign", "-", dest / name])
                sp.check_call(["codesign", "--verify", dest / name])

    def build_local_head(self):
        # The profile lock and single mailbox reader serialize builds. A
        # second click during Cargo reaches us after the first one finishes.
        # Limit reuse to this session so a failed switch can be rebuilt.
        candidate = self.local_candidate
        if candidate and candidate == self.state.get("pending") and self.inspect()[1] == candidate["commit"]:
            try:
                self.verify(candidate)
            except (OSError, RuntimeError):
                pass  # A damaged candidate can still be rebuilt.
            else:
                self.status("ready", candidate["commit"])
                return
        self.build()
        self.local_candidate = self.state["pending"]

    def build(self, merge=False, *, selected=None, expected_head=None):
        self.compiled = self.errors = 0
        self.step = ""
        shown = self.branch, self.head, self.source
        expected = self.inspect()
        require(expected_head is None or expected_head == expected, "HEAD changed")
        if merge:
            require(shown == expected and (selected is None or selected == self.source),
                    "Branch, HEAD or source changed / ブランチ、HEAD、取得元を確認して再実行してください")
            if not self.integrate(expected):
                return
        sha = self.head
        dest = self.root / uuid.uuid4().hex
        dest.mkdir()
        with tempfile.TemporaryDirectory(dir=self.root) as tmp:
            src = Path(tmp) / "source"
            # Export the selected tree through a private index, without touching
            # the working index, fetching refs or copying ignored local inputs.
            src.mkdir()
            env = dict(os.environ, GIT_INDEX_FILE=str(Path(tmp) / "index"))
            output("git", "-C", self.repo, "read-tree", sha, env=env)
            output("git", "-C", self.repo, "checkout-index", "--all",
                   "--prefix=" + str(src) + "/", env=env)
            self.compile(src, dest, sha)
        if expected_head or self.windows:
            self.status("verify", sha)
        version = dict(id=dest.name, commit=sha, hashes={n: digest(dest / n) for n in self.names})
        if self.platform == "darwin":
            # Distinguish a CLI-capable server from older four-binary builds.
            version["method_cli"] = METHOD_CLI
        self.verify(version)
        for name in self.names:
            executable = dest / name
            if self.platform == "darwin" and name == METHOD_CLI:
                # Check both the offline CLI and the server's normal build ID.
                usage = output(executable, "research-harness", "method", "run", "--help",
                               cwd=dest, stdin=sp.DEVNULL, timeout=30)
                require("--preview" in usage and "--approved-plan" in usage,
                        "Missing Method preview or approval support in fuzukue-server")
            if self.windows and name.endswith(".exe"):
                executable = self.windows_copy(version, executable)
            require(self.probe(executable) == sha,
                    f"Build ID mismatch: {name}")
        require(self.inspect() == (expected[0], sha, expected[2]), "Checkout changed during the build")
        self.publish(pending=version, next=None, switch_error=None)
        self.status("ready", sha)

    def windows_copy(self, version, source):
        native = self.box / (version["id"] + "-" + source.name)
        if not native.exists():
            shutil.copy2(source, native)
        require(native.resolve() == native and digest(native) == version["hashes"][source.name],
                "Windows copy mismatch")
        return native

    def prepare_zno(self, *, update_only=False):
        version = self.state.get("current")
        require(self.windows and version and RELAY in version["hashes"],
                "Start a relay-capable Windows Dev build locally first")
        folder = self.verify(version)
        if update_only:
            client = self.windows_copy(version, folder / self.client)
            relay = self.windows_copy(version, folder / RELAY)
            require(self.relay_image(version, client, relay),
                    "Promote a Windows Dev build with client updates first")
        # The tool stays on HNO3. Only the isolated client subdirectory is for ZnO.
        dest = Path(tempfile.mkdtemp(dir=self.desktop, prefix="zno-" + version["id"] + "-"))
        artifacts = [(self.client, dest / REMOTE_CLIENT)]
        if not update_only:
            (dest / "client").mkdir()
            artifacts = [(RELAY, dest / RELAY), (self.client, dest / "client" / REMOTE_CLIENT)]
        for name, path in artifacts:
            shutil.copy2(folder / name, path)
            require(digest(path) == version["hashes"][name], "Dev export hash mismatch")
            print(f"{version['hashes'][name]}  {path}")
        print("Prepared locally from", version["commit"])
        if update_only:
            print(f"$clientHash = '{version['hashes'][self.client]}'")
            print(f"$commit = '{version['commit']}'")
        return dest

    def verify(self, version):
        require(version and re.fullmatch("[0-9a-f]{32}", version["id"]), "No such developer build")
        folder = self.root / version["id"]
        hashes = version["hashes"]
        names = self.names
        if self.platform == "darwin":
            # Rollback clients may resolve a sibling CLI. Verify every recorded
            # legacy CLI, and never accept an untracked copy (even a broken link).
            if LEGACY_CLI in hashes:
                require(version.get("method_cli", True) is True, "Unexpected secretaire record")
                names += (LEGACY_CLI,)
            else:
                require(version.get("method_cli", METHOD_CLI) == METHOD_CLI
                        and not os.path.lexists(folder / LEGACY_CLI), "Verification failed: secretaire")
            require(hashes.keys() == set(names), "Incomplete Mac Dev binary manifest")
        for name in names:
            if name == RELAY and name not in hashes:
                continue  # Pre-relay rollback builds can still run locally.
            path = folder / name
            require(path.resolve() == path and path.is_file() and path.stat().st_size
                    and os.access(path, os.X_OK) and digest(path) == hashes.get(name),
                    f"Verification failed: {name}")
        return folder

    def publish(self, **changes):
        state = {**self.state, **changes}
        save(self.record, state)
        self.state = state

    def promote(self, version):
        old = self.state.get("current")
        if version != old:
            # ZnO tracks each connected build (including new EXE hashes),
            # while local rollback tracks changes of the full commit ID.
            previous = previous_version(self.state)
            same_commit = old is not None and old["commit"] == version["commit"]
            rollback = version == previous
            if old and not same_commit and not rollback:
                # An older checkout or a divergent branch must not be described
                # as a forward update. A missing history is also ambiguous.
                try:
                    self.git("merge-base", "--is-ancestor", old["commit"], version["commit"])
                except sp.CalledProcessError:
                    rollback = True
            self.publish(current=version, previous=previous if same_commit else old,
                         pending=None, next=None, switch_error=None,
                         promotion=self.state.get("promotion", 0) + 1, rollback=rollback)
        elif self.state.get("next"):
            self.publish(next=None)

    def relay_image(self, version, client, relay):
        # Older relay builds reject unknown bootstrap fields. Probe the binaries
        # themselves, including builds produced by an earlier supervisor.
        expected = version["commit"] + " dev-client-v1"
        if not all(self.probe(path, "--dev-update") == expected for path in (relay, client)):
            return {}
        require(digest(client) == version["hashes"][self.client], "Dev client changed")
        return dict(commit=version["commit"], sha256=version["hashes"][self.client],
                    size=client.stat().st_size)

    def relay_current(self, version, image):
        require(version == self.state.get("current"), "Dev client is not promoted")
        if not image:
            return {}
        require(image["commit"] == version["commit"] and image["sha256"] == version["hashes"][self.client],
                "Dev relay image does not match current")
        return dict(current=dict(**image, promotion=self.state.get("promotion", 1),
                                 rollback=self.state.get("rollback", False)))

    def request(self, action):
        if self.queued or (self.update and self.update.phase not in ("idle", "failed", "local")):
            return
        if self.update:
            # Keep automatic two-device consent separate from a local build.
            # ZnO sees Local immediately, even while Cargo blocks the loop.
            self.update.release()
            self.update.detail = None
            self.update.show("local")
        try:
            if action == "head":
                self.build_local_head()
            elif action in ("sync", "sync:upstream/main", "sync:origin/main"):
                # Older clients always label their sync action upstream/main.
                self.build(True, selected=action.partition(":")[2] or "upstream/main")
            elif action in ("pending", "previous"):
                candidate = self.state.get(action)
                if action == "previous" and not previous_version(self.state):
                    self.status("error", SWITCH_ERRORS["previous"])
                    return
                self.step = "verify"
                self.verify(candidate)
                # A fresh Start Menu launch gets a new control directory and
                # no in-memory queue. Persist consent before acknowledging it.
                try:
                    self.publish(next=action, switch_error=None)
                except OSError:
                    self.status("error", SWITCH_ERRORS["queue"])
                    return
                self.queued = candidate
                self.status("close", candidate["commit"])
        except Exception as error:
            self.status("error", str(error))
        finally:
            if self.update and not self.queued:
                self.update = Update(self, self.update.run)

    def session(self, version, *, background=False):
        self.step = ""
        self.local_candidate = None
        self.start_step = "verify"
        folder = self.verify(version)
        instance = None
        self.start_step = "relay"
        policy = self.root / "zno-relay.json"
        if self.windows and (policy.exists() or policy.is_symlink()):
            info = policy.lstat()
            require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                    and not info.st_mode & 0o022 and info.st_nlink == 1 and info.st_size <= 8192,
                    "Expected a private, regular Dev device file")
            if RELAY in version["hashes"]:
                try:
                    device = json.loads(policy.read_bytes())
                except ValueError as error:
                    raise RuntimeError("Invalid Dev device file") from error
                instance = dict(device=device, secret=list(os.urandom(32)))
            else:
                print("Dev relay unavailable on this older build", file=sys.stderr)
        run = Path(tempfile.mkdtemp(dir=self.root, prefix="run-"))
        box = self.box
        for name in ("connected", "action", "status.json", "progress.json", "head.json",
                     "host.json", "peer.json", "host-quit.json", "grant.json"):
            (box / name).unlink(missing_ok=True)
        self.queued = None
        home = self.root / "server"
        home.mkdir(exist_ok=True)
        key = run / "owner"
        env = dict(os.environ, XDG_STATE_HOME=str(self.root / "state"))
        # Desktop launchers (in particular wsl.exe --exec) skip the login
        # shell. Keep the existing CLI preference and also find user installs.
        local_bin = str(Path.home() / ".local" / "bin")
        service_path = os.get_exec_path(env)
        if local_bin not in service_path:
            service_path.append(local_bin)
        workers = []
        start = sp.Popen
        if self.mac:
            self.mac.track(run)
            start = partial(self.mac.spawn, run)

        def spawn(name, args, log, handoff=None):
            stop = run / (name + ".idle")
            with log.open("w") as stream:
                proc = start([folder / name, *args], stdout=stream, stderr=stream,
                             stdin=sp.PIPE if handoff else None,
                             cwd=folder, env=dict(env, PATH=os.pathsep.join(service_path),
                                                  **({"FUZUKUE_DEV_RELAY": "1"} if handoff else {}),
                                                  **({"FUZUKUE_DEV_IDLE": str(run / (name + ".probe"))}
                                                     if self.windows else {}),
                                                  FUZUKUE_IDLE_SHUTDOWN_FILE=str(stop)))
            workers.append((proc, stop))
            if handoff:
                with proc.stdin:
                    bootstrap(proc, handoff)
            return proc

        def wait(probe):
            for _ in range(600):
                require(all(p.poll() is None for p, _ in workers), f"Startup failed: {run}")
                value = probe()
                if value:
                    return value
                time.sleep(.1)
            raise RuntimeError(f"Startup timed out: {run}")

        client = None
        relay = None
        try:
            self.start_step = "toryo"
            log = run / "toryo.log"
            spawn("toryo-server", [self.root / "toryo", "developer", "--agent-owner",
                                   "--owner-key-file", key], log)
            socket = wait(lambda: next((s for s in log.read_text().splitlines()
                                        if s.startswith("/") and Path(s).is_socket()), None))
            mac = self.platform == "darwin"
            workspace = self.state.get("mac_project") if mac else None
            if workspace:
                try:
                    open_mac_project(folder / "toryo", socket, key, workspace, self.repo)
                except (OSError, sp.SubprocessError, RuntimeError, ValueError, KeyError, TypeError):
                    workspace = None
                    with log.open("a") as stream:
                        print("Toryo checkout unavailable. Review the project with install-dev.sh.", file=stream)
            self.start_step = "server"
            adapter = self.state.get("mac_adapter", "codex") if mac else "codex"
            require(adapter in ("codex", "claude"), "Unknown Dev model adapter")
            (home / "config.toml").write_text(server_config(socket, key, adapter, workspace, mac=mac))
            server_log = run / "server.log"
            spawn("fuzukue-server", ["serve", "--home", home], server_log, instance)
            address = wait(lambda: re.search(r"listening on (127\.0\.0\.1:\d+)\s", server_log.read_text()))[1]
            if instance:
                self.start_step = "relay"
                def handoff_ready():
                    log = server_log.read_text()
                    require("Dev handoff failed:" not in log, f"Dev handoff failed: {server_log}")
                    return re.search(r"(?m)^Dev handoff (\d+) (\[[\d,]+\])$", log)
                target = wait(handoff_ready)
            self.start_step = "verify"
            exe = folder / self.client
            env.update(FUZUKUE_DEV_CONTROL=str(box), FUZUKUE_CLIENT_STATE_DIR=str(self.desktop / "profile"))
            resident = self.mac
            if resident:
                env.update(FUZUKUE_RESIDENT_PROFILE=str(self.root),
                           FUZUKUE_DEV_LOGIN_PLIST=str(MacLogin(self.root).path))
            if self.windows:
                exe = self.windows_copy(version, exe)
                env.update(WSLENV="FUZUKUE_DEV_CONTROL/pw:FUZUKUE_CLIENT_STATE_DIR/pw")
            self.start_step = "client"
            self.status("starting", version["commit"])

            def open_client():
                nonlocal client
                marker = box / "connected"
                marker.unlink(missing_ok=True)
                (box / "action").unlink(missing_ok=True)
                client = start([exe, address], env=env, cwd=exe.parent)

                def connected():
                    require(client.poll() is None, "Client exited before connecting")
                    return marker.exists() and marker.read_text() == version["commit"]
                try:
                    wait(connected)
                except RuntimeError:
                    if resident and client.poll() is None:
                        # A failed startup is the only GUI we may terminate.
                        client.terminate()
                        try:
                            client.wait(timeout=5)
                        except sp.TimeoutExpired:
                            client.kill()
                            client.wait()
                    raise

            if not background:
                open_client()
            if instance:
                self.start_step = "relay"
                tool = self.windows_copy(version, folder / RELAY)
                self.verify(version)
                # A probe may fail even for an intact copy. Finish all probes
                # before committing the switch, then publish only current.
                image = self.relay_image(version, exe, tool)
                supports_head = all(self.probe(path, "--dev-head") == version["commit"] + " dev-head-v1"
                                    for path in (tool, exe))
            if self.transition:
                require(self.transition[0] == version and instance and image and supports_head,
                        "Wrong Dev promotion")
                require(digest(exe) == version["hashes"][self.client] and
                        digest(tool) == version["hashes"][RELAY], "Dev copies changed")
            self.start_step = "promote"
            if not background:
                self.promote(version)
            if instance:
                hashes = {tool: version["hashes"][RELAY]}
                if self.launcher:
                    hashes[self.launcher] = self.state["launcher_hash"]
                relay = Relay(tool, dict(instance=instance, port=int(target[1]), pin=json.loads(target[2]),
                                         **self.relay_current(version, image)),
                              run / "relay.log", [client, *(proc for proc, _ in workers)],
                              launcher=self.launcher, hashes=hashes)
                if supports_head:
                    self.update = Update(self, run, self.transition[1] if self.transition else None)
            self.transition = None
            failure = SWITCH_ERRORS.get(self.state.get("switch_error"))
            try:
                self.inspect()
            except Exception as error:
                failure = failure or str(error) or CHECKOUT
            if failure:
                self.status("error", failure)
                if self.state.get("switch_error"):
                    self.publish(switch_error=None)
            else:
                self.status("running", version["commit"])
            action = box / "action"
            while True:
                exited = client is None or client.poll() is not None
                if resident and not exited:
                    if resident.exiting or any(proc.poll() is not None for proc, _ in workers):
                        return None
                    resident.reopen.unlink(missing_ok=True)
                if action.exists() and action.stat().st_size and not self.queued:
                    command = action.read_text()
                    action.unlink()
                    # A fast window close can beat the polling interval. Only
                    # consume an explicit switch on a clean exit, never a build.
                    allowed = not exited or (client is not None and client.returncode == 0
                                             and command in ("pending", "previous"))
                    if allowed:
                        self.request(command)
                if exited:
                    if not resident:
                        break
                    # request() already saved the exact local choice. Use the
                    # common exit path to cancel it if the client crashed.
                    if self.queued and (client.returncode != 0 or not resident.stop.is_file()):
                        break
                    self.queued = None
                    if not resident.wait_for_client(workers):
                        return None
                    # An older login item may have started the current build
                    # in the background with an update awaiting a real window.
                    if background and self.state.get("next"):
                        return self.state[self.state["next"]]
                    resuming = resident.stop.is_file()
                    try:
                        self.verify(version)
                        self.status("starting", version["commit"])
                        open_client()
                        self.status("running", version["commit"])
                        if resuming:
                            resident.stop.unlink(missing_ok=True)
                    except (OSError, RuntimeError) as error:
                        # A failed UI launch must not end a healthy resident job.
                        self.status("error", "Client failed to connect")
                        print("Could not reconnect Dev:", error, file=sys.stderr)
                    continue
                if self.update and not self.queued:
                    try:
                        self.update.tick(relay.issue, all(p.poll() is None for p, _ in workers))
                    except Exception as error:
                        phase = self.update.phase
                        detail = CHECKOUT if phase == "checking" else (
                            CHANGED if str(error) == "Dev checkout changed" else UPDATE_FAILED)
                        self.update.fail(BUILD_ERRORS.get(phase, detail))
                time.sleep(.1 if self.update and self.update.phase not in ("idle", "local") else .25)
            if client.returncode == 0 and self.update and self.update.accepted():
                # The host choice survives a drain interruption. The ZnO
                # consent ticket remains scoped to this live supervisor.
                self.publish(next="pending", switch_error=None)
                self.queued = self.update.candidate
                self.transition = (self.queued, self.update.ticket)
            if self.queued and client.returncode != 0:
                self.publish(next=None, switch_error="exit")
            return self.queued if client.returncode == 0 else None
        except Exception:
            if client and client.poll() is None and version != self.state.get("current"):
                self.status("error", SWITCH_ERRORS[self.start_step])
            raise
        finally:
            if self.update:
                self.update.release()
                self.update = None
            if relay:
                relay.close()
            if not self.mac and client and client.poll() is None:
                print("Close the developer window to continue / 開発版を閉じてください", flush=True)
                client.wait()
            for worker, stop in reversed(workers):
                stop.touch()
                worker.wait()
            key.unlink(missing_ok=True)
            if self.mac:
                if client and client.poll() is None:
                    # A worker failed while a window was open. Keep the lease
                    # record so another launch cannot duplicate that window.
                    self.mac.exiting = True
                else:
                    self.mac.last_run.unlink(missing_ok=True)

    def advertise(self):
        self.lock.truncate(0)
        self.lock.write(self.box.name)
        self.lock.flush()

    def run(self, choice, *, login=False, background=False):
        if self.mac:
            if login:
                # A new or rolled-back build needs a real interactive handshake.
                if self.state.get("next") or not self.state.get("current"):
                    return
                background = private_file(self.mac.enabled)
            if background:
                if not self.state.get("current"):
                    return
                choice = "current"
        if not choice and not self.state.get("current") and not self.state.get("pending"):
            self.build()
        if choice == "previous":
            require(previous_version(self.state), SWITCH_ERRORS["previous"])
        choice = choice or self.state.get("next")
        if choice == "previous" and not previous_version(self.state):
            # An old queued duplicate must not prevent the normal launch.
            choice = "current"
        version = self.state.get(choice) if choice else self.state.get("current") or self.state.get("pending")
        require(version, "No such developer build")
        while version and not (self.mac and self.mac.stopping()):
            try:
                version = self.session(version, background=background)
                background = False
            except Exception as error:
                current = self.state.get("current")
                if not current or current == version or (self.mac and self.mac.stopping()):
                    raise
                self.transition = None
                print("Restoring previous build:", error, file=sys.stderr)
                self.publish(next=None, switch_error=self.start_step)
                version = current

    def reusable(self, sha):
        # Legacy builds remain launchable, but the server may lack the CLI.
        for key in ("current", "pending"):
            version = self.state.get(key)
            if not version or version.get("commit") != sha:
                continue
            if not set(self.names).issubset(version.get("hashes", {})):
                continue
            if self.platform == "darwin" and version.get("method_cli") != METHOD_CLI:
                continue
            try:
                self.verify(version)
            except (OSError, RuntimeError) as error:
                print(f"Damaged {key} copy: {error}", file=sys.stderr)
                continue
            return key
        return None

    def install(self, rollback, dry_run, no_launch=False):
        launcher = self.root / "fuzukue-dev"
        if rollback:
            # Undo an untried replacement first. Never overwrite a good version
            # until its replacement has acknowledged the connection.
            choice = "current" if self.state.get("next") in ("pending", "current") else "previous"
            version = self.state.get("current") if choice == "current" else previous_version(self.state)
            require(version and launcher.is_file(), "No working developer build to roll back to")
            self.verify(version)
            print(f"Rollback on next start: {version['commit']} ({choice})")
            if not dry_run:
                self.publish(next=choice)
            return

        branch, sha, source = self.inspect()
        require(self.repo == Path(__file__).resolve().parents[1],
                "Run install-dev from the explicitly trusted checkout")
        for name in ("Cargo.lock", "crates/fuzukue/Cargo.lock", "scripts/dev-self-build.py",
                     "scripts/dev-launcher.py", "crates/fuzukue/src/client/developer.rs"):
            self.git("cat-file", "-e", f"{sha}:{name}")
        prerequisites(self.platform)
        print(f"Sync source: {source} → {CANONICAL}" if source else "Local HEAD only / 取得元なし")
        print(f"{self.platform}  {self.repo} [{branch}] {sha}\n"
              f"Developer state: {self.root}\nDesktop: {self.desktop}\nLauncher: {launcher}")
        choice = self.reusable(sha)
        print(f"Reuse verified {choice}" if choice else "Build client, server and Toryo from local HEAD")
        first_launch = not (no_launch or self.state.get("desktop_installed") or self.state.get("current"))
        if dry_run:
            print("Would register per-user fuzukue Dev" +
                  (" and open it once in a desktop session" if first_launch else ""))
            return

        desktop = runpy.run_path(str(Path(__file__).with_name("dev-launcher.py")))
        if self.windows:
            target = self.desktop / "fuzukue-dev.exe"
            require(self.launcher or not (target.exists() or target.is_symlink()),
                    "Refusing to overwrite an unrelated Dev launcher")
            (self.box / "entry.txt").write_text("\n".join(desktop["windows_args"](launcher)))
            (self.box / "cargo.txt").write_text(output("wslpath", "-w", shutil.which("cargo.exe")))
            (self.box / "launcher.rs").write_bytes(sp.check_output(
                ["git", "-C", self.repo, "show", f"{sha}:scripts/dev-launcher.rs"]))
            sp.check_call(["rustc.exe", "--edition=2021", "launcher.rs", "-o", target.name],
                          cwd=self.box)
            self.launcher = self.box / target.name

        if not choice:
            self.build()
            choice = "pending"
        # Keep the entry point usable even when the fork changes branches.
        # Use the committed supervisor, never a future working-tree script.
        helper = self.root / f"supervisor-{sha}.py"
        code = sp.check_output(["git", "-C", self.repo, "show", f"{sha}:scripts/dev-self-build.py"])
        # GUI launchers do not normally source the user's shell profile.
        python = shlex.quote(str(Path(shutil.which("python3")).absolute()))
        bins = dict.fromkeys(str(Path(shutil.which(tool)).absolute().parent)
                             for tool in ("cargo", "git", "python3"))
        if self.platform == "darwin":
            tools = mac_tools()
            bins.update(dict.fromkeys(str(path.parent) for path in tools.values()))
            print("新規プロフィールの初期値は「編集のみ」。変更はチャット設定、または全体設定の「既定の権限モード」から。")
            if sys.stdin.isatty() and sys.stderr.isatty():
                adapter = mac_adapter(tools)
                folder = self.verify(self.state[choice])
                setup = sp.run([folder / "toryo", "dev-setup", self.root / "toryo", self.repo,
                                self.state.get("mac_project") or "-"],
                               stdout=sp.PIPE, text=True)
                project = setup.stdout.strip()
                if setup.returncode or not re.fullmatch(r"workspace-[0-9a-f]{16}", project):
                    project = None
                    print("Toryo の既定の作業先は無効です。再設定はターミナルから install-dev.sh を実行してください。")
                self.publish(mac_project=project, mac_adapter=adapter)
            elif not self.state.get("mac_project"):
                print("Toryo の初回許可には対話端末で install-dev.sh を実行してください。")
        wrapper = ("#!/bin/sh\nset -eu\n"
                   f'export PATH={shlex.quote(":".join(bins))}:"$PATH"\n'
                   f"exec {python} -I {shlex.quote(str(helper))} "
                   f'--trusted-checkout {shlex.quote(str(self.repo))} "$@"\n')
        for path, data, mode in ((helper, code, 0o600), (launcher, wrapper.encode(), 0o700)):
            with tempfile.NamedTemporaryFile(dir=self.root, delete=False) as tmp:
                tmp.write(data)
                os.fchmod(tmp.fileno(), mode)
            Path(tmp.name).replace(path)
        if self.windows:
            self.launcher.replace(target)
            self.launcher = target
            self.publish(launcher_hash=digest(target))
        if self.platform == "darwin":
            MacLogin(self.root).migrate()
        command = desktop["register"](self.platform, launcher, first_launch)
        self.publish(next=choice if choice == "pending" else None, desktop_installed=True)
        if not command:
            print("Automatic launch skipped. Open fuzukue Dev from the desktop menu or run manually.")
        location = " (WSL)" if self.windows else ""
        print(f"Manual launch{location}: {shlex.quote(str(launcher))}")
        if command:
            return lambda: desktop["start"](command, launcher)


def prerequisites(platform):
    commands = ["git", "cargo", "rustc", "cc", "c++"]
    guidance = "Install Rust stable and the C/C++ build tools."
    if platform == "darwin":
        commands += ["codesign", "xcrun"]
        guidance += " Install Xcode and Command Line Tools."
    else:
        commands += ["pkg-config"]
        guidance += " Install build-essential, pkg-config and libssl-dev."
    if platform == "windows":
        commands += ["cargo.exe", "rustc.exe"]
        guidance += " Enable WSL interoperability and install Windows Rust MSVC and C++ Build Tools."
    missing = [name for name in commands if not shutil.which(name)]
    require(not missing, f"Missing: {', '.join(missing)}. {guidance}")
    if platform == "linux":
        libs = ["fontconfig", "xcb", "xkbcommon", "xkbcommon-x11"]
        require(sp.run(["pkg-config", "--exists", *libs]).returncode == 0,
                "Install libfontconfig1-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev")
    elif platform == "windows":
        require("host: x86_64-pc-windows-msvc" in output("rustc.exe", "-vV"),
                "Select Rust stable x86_64-pc-windows-msvc on Windows")
    elif platform == "darwin":
        require(sp.run(["xcrun", "--find", "clang"], stdout=sp.DEVNULL).returncode == 0,
                "Select Xcode and install Command Line Tools")


def launch_mac(root, args):
    if not root.exists() and (args.background or args.login or args.stop):
        return
    if not (args.resident or args.start_at_login or args.finder):
        root.mkdir(exist_ok=True, mode=0o700)
    require(root.resolve() == root and root.is_dir() and root.stat().st_uid == os.getuid()
            and not root.stat().st_mode & 0o022, "Unsafe Mac Dev profile")
    login = MacLogin(root)
    if args.resident:
        return login.configure(args.resident == "on", combined=True)
    if args.start_at_login:
        if args.start_at_login != "status":
            login.configure(args.start_at_login == "on")
        print("on" if login.enabled() else "off", login.path)
        return
    if args.finder:
        return login.desktop_open()
    if args.stop:
        print("Stop Dev after closing the window and finishing jobs? [yes/N] ", end="", flush=True)
        if sys.stdin.readline().strip() != "yes":
            return
    with login.gate():
        if args.login and not login.enabled():
            return
        if args.background and not private_file(root / "resident-server"):
            return
        try:
            dev = Developer(args.trusted_checkout, root, root)
        except ProfileBusy:
            if args.start:
                raise
            if not (args.login or args.background):
                MacSession.request(root, stop=args.stop)
            return
        dev.advertise()

    mac = dev.mac
    previous = signal.signal(signal.SIGTERM, mac.shutdown)
    try:
        mac.recover()
        if args.stop:
            return
        dev.run(args.start, login=args.login, background=args.background)
        while True:
            # A launch can arrive while the last workers drain. Keep the
            # profile lease until that open has an owner.
            with login.gate():
                if mac.exiting or not mac.reopen.exists():
                    dev.lock.close()
                    break
                mac.reopen.unlink()
                mac.stop.unlink(missing_ok=True)
            dev.run(None)
    finally:
        signal.signal(signal.SIGTERM, previous)
        if not dev.lock.closed:
            with login.gate():
                dev.lock.close()
        shutil.rmtree(dev.box)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trusted-checkout", required=True, type=Path)
    parser.add_argument("--start", choices=["current", "previous", "pending"])
    mac = parser.add_mutually_exclusive_group()
    mac.add_argument("--finder", "--open", action="store_true", help=argparse.SUPPRESS)
    mac.add_argument("--background", action="store_true", help=argparse.SUPPRESS)
    mac.add_argument("--resident", choices=["on", "off"], help="Set both Mac Dev residency and login startup")
    mac.add_argument("--login", action="store_true", help=argparse.SUPPRESS)
    mac.add_argument("--start-at-login", choices=["on", "off", "status"],
                     help="Add, remove or inspect the Mac Dev login item")
    mac.add_argument("--stop", action="store_true", help="Stop Mac Dev after closing the window and finishing jobs")
    export = parser.add_mutually_exclusive_group()
    export.add_argument("--export-zno-update", action="store_true",
                        help="Export only the promoted update-capable Windows Dev executable")
    export.add_argument("--prepare-zno-client", action="store_true",
                        help="Export the verified Windows Dev client locally without launching it")
    parser.add_argument("--revoke-workspace", metavar="ID", help="Withdraw Mac Dev command approvals while Dev is closed")
    parser.add_argument("--install", action="store_true")
    parser.add_argument("--windows-wsl2", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--no-launch", action="store_true", help="Register the shortcut without opening the app")
    parser.add_argument("--rollback", action="store_true")
    args = parser.parse_args()
    maintenance = (args.install or args.start or args.prepare_zno_client or args.export_zno_update
                   or args.revoke_workspace is not None or args.windows_wsl2)
    controls = args.finder or args.login or args.start_at_login or args.stop or args.background or args.resident
    if controls and (sys.platform != "darwin" or maintenance):
        parser.error("Use Mac Dev session controls separately with the installed Mac launcher")
    if args.revoke_workspace is not None:
        if (sys.platform != "darwin" or args.install or args.start or args.prepare_zno_client
                or args.export_zno_update or not re.fullmatch(r"workspace-[0-9a-f]{16}", args.revoke_workspace)):
            parser.error("Use --revoke-workspace workspace-ID separately with the Mac Dev launcher")
    if (args.prepare_zno_client or args.export_zno_update) and (args.install or args.start):
        parser.error("Use Dev client export separately from install or start")
    if (args.install and args.start) or (not args.install and (args.dry_run or args.rollback or args.no_launch)):
        parser.error("Use --dry-run, --no-launch or --rollback with install-dev, and --start with the launcher")
    os.umask(0o077)
    for name in list(os.environ):
        if name.startswith(("GIT_", "FUZUKUE_", "LABO_", "TORYO_")):
            del os.environ[name]
    os.environ.update(GIT_TERMINAL_PROMPT="0", GIT_NO_REPLACE_OBJECTS="1", GIT_OPTIONAL_LOCKS="0",
                      GIT_NO_LAZY_FETCH="1")
    root = Path.home() / ".fuzukue-dev"
    if sys.platform == "darwin" and not (args.install or args.windows_wsl2 or args.revoke_workspace
                                          or args.prepare_zno_client or args.export_zno_update):
        return launch_mac(root, args)
    require(shutil.which("git"), "Install Git and add it to PATH")
    desktop = root
    require(sys.platform in ("darwin", "linux"), "Use macOS, Linux or WSL2")
    kernel = os.uname().release.lower()
    wsl = sys.platform == "linux" and "microsoft" in kernel and bool(os.getenv("WSL_DISTRO_NAME") or shutil.which("wslpath"))
    if args.windows_wsl2 or wsl:
        require(wsl and "wsl2" in kernel and os.uname().machine == "x86_64",
                "Use Windows x64 with WSL2. Check wsl.exe --list --verbose")
        require(shutil.which("powershell.exe") and shutil.which("wslpath"),
                "Enable WSL interoperability and Windows PATH integration")
        local = os.getenv("LOCALAPPDATA") if not args.install else None
        local = local or output("powershell.exe", "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command",
                       "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $env:LOCALAPPDATA").strip()
        require(re.match(r"^[A-Za-z]:\\", local), "Expected a local Windows profile")
        desktop = Path(output("wslpath", "-u", local)) / "fuzukue-dev"
    dev = Developer(args.trusted_checkout, root, desktop, dry_run=args.dry_run)
    after_install = None
    try:
        if args.revoke_workspace:
            folder = dev.verify(dev.state.get("pending") or dev.state.get("current"))
            sp.check_call([folder / "toryo", "dev-revoke", root / "toryo", args.revoke_workspace])
            if dev.state.get("mac_project") == args.revoke_workspace:
                dev.publish(mac_project=None)
            print("Toryo の実行許可を取り消しました。", args.revoke_workspace)
        elif args.prepare_zno_client or args.export_zno_update:
            dev.prepare_zno(update_only=args.export_zno_update)
        elif args.install:
            after_install = dev.install(args.rollback, args.dry_run, args.no_launch)
        else:
            dev.run(args.start)
    finally:
        if not args.dry_run:
            shutil.rmtree(dev.box)
            dev.lock.close()
    # The new supervisor takes this same lock. Never start it on an error path.
    if after_install:
        after_install()


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, sp.SubprocessError) as error:
        sys.exit(f"Developer mode stopped / 開発版を停止しました: {error}")
