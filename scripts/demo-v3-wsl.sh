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
    --demo|'') backend=--demo ;;
    *) exit 2 ;;
esac
echo "WSL demo folder: $run" >&2
seed_example() {
    # Do not replace a manuscript, including one left by a partial first run.
    [[ -e "$2" || -L "$2" ]] || (set -C; cat -- "$1" >"$2")
}
mkdir -p -- "$run/documents" "$run/course"
if [[ ! -e "$run/examples-ready" && ! -L "$run/examples-ready" ]]; then
    mkdir -p "$run/documents/数学"
    seed_example examples/yumark_structure/main.yu "$run/documents/数学/月までの距離.yu"
    seed_example examples/yumark_slides/main.yu "$run/course/曲線.yu"
    touch "$run/examples-ready"
fi
bin=$(mktemp -d "$run/bin.XXXXXXXXXX")
# A mounted Windows drive may not permit direct execution.
install -m 700 linux/fuzukue-v3-server linux/yumark_canvas "$bin/"
export FUZUKUE_YUMARK_CANVAS="$bin/yumark_canvas" YUMARK_FONTS="$PWD/fonts"
"$bin/fuzukue-v3-server" --desktop --root "$run/documents" --folder "講義=$run/course" \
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
