#!/usr/bin/env bash
# Run by Start-WSL.cmd in the packaged data directory. Keep edits after exit.
set -eu
umask 077
base="$HOME/.local/share/fuzukue-v3/demo"
mkdir -p "$base"
run=$(mktemp -d "$base/XXXXXXXXXX")
echo "WSL demo folder: $run" >&2
mkdir -p "$run/documents/数学" "$run/course" "$run/bin"
cp examples/yumark_structure/main.yu "$run/documents/数学/月までの距離.yu"
cp examples/yumark_slides/main.yu "$run/course/曲線.yu"
# A mounted Windows drive may not permit direct execution.
install -m 700 linux/fuzukue-v3-server linux/yumark_canvas "$run/bin/"
export FUZUKUE_YUMARK_CANVAS="$run/bin/yumark_canvas" YUMARK_FONTS="$PWD/fonts"
"$run/bin/fuzukue-v3-server" --root "$run/documents" --folder "講義=$run/course" \
    --home "$run/server" --demo --listen 127.0.0.1:0 </dev/null &
pid=$!
finish_demo() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" || true
    rm -f "$run/bin/fuzukue-v3-server" "$run/bin/yumark_canvas"
    rmdir "$run/bin"
}
trap finish_demo EXIT
# The parent owns this pipe. Do not rely on a PID from outside WSL.
while kill -0 "$pid" 2>/dev/null; do
    if IFS= read -r -t 1 _; then break; else status=$?; fi
    if ((status <= 128)); then break; fi
done
