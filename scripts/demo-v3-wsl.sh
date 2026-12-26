#!/usr/bin/env bash
# Run when Windows + WSL is selected in the packaged data directory. Keep edits after exit.
set -eu
umask 077
run="${FUZUKUE_V3_WSL_DEMO_ROOT:-$HOME/.local/share/fuzukue-v3/desk}"
case ${1-} in
    --check-codex|--check-agents|--session-status|--stop-session)
        # These commands must neither open the store nor start a listener.
        case $1 in
            --check-codex) set -- --check-codex ;;
            --check-agents) set -- --check-agents --home "$run/server" ;;
            --session-status) set -- --session-status --home "$run/server" ;;
            --stop-session)
                [[ ${2-} =~ ^[0-9a-f]{32}$ ]] || exit 2
                set -- --stop-session "$2" --home "$run/server" ;;
        esac
        probe=$(mktemp)
        trap 'rm -- "$probe"' EXIT
        install -m 700 linux/fuzukue-v3-server "$probe"
        "$probe" "$@"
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
finish_demo() {
    rm -f "$bin/fuzukue-v3-server" "$bin/yumark_canvas"
    rmdir "$bin"
}
trap finish_demo EXIT
# A mounted Windows drive may not permit direct execution.
install -m 700 linux/fuzukue-v3-server linux/yumark_canvas "$bin/"
if [[ $backend == --auto-codex ]]; then
    backend=--demo
    if [[ $("$bin/fuzukue-v3-server" --check-agents --home "$run/server") == local ]]; then backend=--agents; fi
fi
export FUZUKUE_YUMARK_CANVAS="$bin/yumark_canvas" YUMARK_FONTS="$PWD/fonts"
# A second window may be using this server when the first closes its pipe.
# Keep the executable copies until the server itself finishes.
"$bin/fuzukue-v3-server" --desktop --reuse --root "$run/documents" "${folders[@]}" \
    --home "$run/server" "$backend" --listen 127.0.0.1:0 </dev/null
