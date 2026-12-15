#!/usr/bin/env bash
# Use the same assets that would be attached to the release. Python is CI-only.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
assets=$1
tag=$2
work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-one-line.XXXXXXXX")
work=$(cd "$work" && pwd -P)
export HOME="$work/Test Home & Notes"
export LC_ALL=en_US.UTF-8
export XDG_CONFIG_HOME="$HOME/.config"
unset XDG_STATE_HOME DEVELOPER_DIR
unset FUZUKUE_SERVICE FUZUKUE_SELF_UPDATE_READY FUZUKUE_SELF_UPDATE_SOURCE FUZUKUE_SERVER_CONFIG
for tool in sh bash awk codesign cp curl defaults id launchctl mkdir mktemp mv open osascript \
    plutil rm shasum shlock sleep stat sw_vers sysctl tar touch uname unzip xcode-select; do
    (PATH=/usr/bin:/bin:/usr/sbin:/sbin; command -v "$tool") || exit 1
done
fixture="$work/fixture"
domain="gui/$(id -u)"
mkdir -p "$fixture" "$HOME"
cp "$assets/"*.tar.gz "$assets/SHA256SUMS-macos" "$fixture/"
commit=$(plutil -extract commit raw -o - "$assets/macos-release-manifest.json")
printf '%s %s\n' "$tag" "$commit" > "$fixture/release"
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')

flags=(--skip-agents --fixture "$fixture" --test-port "$port")
gui=false
if launchctl print "$domain" >/dev/null 2>&1; then
    gui=true
else
    echo 'No GUI launchd domain. Exercising installation and updates without loading the LaunchAgents.'
    flags+=(--stage-only)
fi
cleanup() {
    result=$?
    trap - EXIT
    if ((result != 0)); then
        for log in "$HOME"/Library/Logs/fuzukue/v2/*.log "$work"/direct*.log; do
            if [[ -f $log ]]; then tail -n 80 "$log"; fi
        done
    fi
    if [[ -d $v2_base && -e $v2_app ]]; then sh "$root/install.sh" --v2 --uninstall "${flags[@]}" || result=1; fi
    rm -rf "$work"
    exit "$result"
}
v2_base="$HOME/Library/Application Support/fuzukue/v2"
v2_app="$HOME/Applications/fuzukue-v2.app"
trap cleanup EXIT

# Exercise the bundled v2 service even without a GUI launchd domain.
sh "$root/install.sh" --v2 "${flags[@]}"
cmp "$root/install.sh" "$v2_app/Contents/Resources/install.sh"
python3 - "$gui" "$port" "$v2_app" "$v2_base" <<'PY'
import json, os, signal, socket, subprocess, sys, time

gui, port, app, base = sys.argv[1:]
child = None
if gui == "false":
    child = subprocess.Popen(["/bin/sh", app + "/Contents/Resources/start-v2.sh", base],
                             start_new_session=True)
try:
    for attempt in range(60):
        if child and child.poll() is not None:
            raise RuntimeError("Packaged v2 service exited")
        try:
            stream = socket.create_connection(("127.0.0.1", int(port)), timeout=5)
            break
        except ConnectionRefusedError:
            time.sleep(1)
    else:
        raise RuntimeError("Packaged v2 service did not listen")
    with stream, stream.makefile("rb") as replies:
        stream.sendall(b'{"op":"list_threads"}\n')
        assert json.loads(replies.readline())["type"] == "threads"
finally:
    if child:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        child.wait(timeout=30)
PY
sh "$root/install.sh" --v2 --uninstall "${flags[@]}"
[[ ! -e $v2_app && -s $v2_base/config.toml ]]
