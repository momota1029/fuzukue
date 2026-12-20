#!/usr/bin/env bash
# Run when Windows + WSL is selected in the packaged data directory. Keep edits after exit.
set -eu
umask 077
run="${FUZUKUE_V3_WSL_DEMO_ROOT:-$HOME/.local/share/fuzukue-v3/desk}"
case ${1-} in
    --check-codex)
        probe=$(mktemp)
        trap 'rm -f "$probe"' EXIT
        install -m 700 linux/fuzukue-v3-server "$probe"
        "$probe" --check-codex
        exit ;;
    --local-codex) backend=--local-codex ;;
    --auto-codex) backend=--auto-codex ;;
    --demo|'') backend=--demo ;;
    *) exit 2 ;;
esac
echo "WSL demo folder: $run" >&2
mkdir -p -- "$run/documents"
# Retain the old course alias for installations with files saved there.
folders=()
if [[ -d "$run/course" ]]; then folders=(--folder "講義=$run/course"); fi
bin=$(mktemp -d "$run/bin.XXXXXXXXXX")
# A mounted Windows drive may not permit direct execution.
install -m 700 linux/fuzukue-v3-server linux/yumark_canvas "$bin/"
if [[ $backend == --auto-codex ]]; then
    backend=--demo
    if [[ $("$bin/fuzukue-v3-server" --check-codex) == local ]]; then backend=--local-codex; fi
fi
export FUZUKUE_YUMARK_CANVAS="$bin/yumark_canvas" YUMARK_FONTS="$PWD/fonts"
"$bin/fuzukue-v3-server" --desktop --root "$run/documents" "${folders[@]}" \
    --home "$run/server" "$backend" --listen 127.0.0.1:0 </dev/null &
pid=$!
finish_demo() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" || true
    rm -f "$bin/fuzukue-v3-server" "$bin/yumark_canvas"
    rmdir "$bin"
}
trap finish_demo EXIT
# The parent owns this pipe. Do not rely on a PID from outside WSL.
while kill -0 "$pid" 2>/dev/null; do
    if IFS= read -r -t 1 _; then break; else status=$?; fi
    if ((status <= 128)); then break; fi
done
