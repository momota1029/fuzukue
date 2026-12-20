#!/usr/bin/env bash
# Installed as data/scripts/start-v3-linux.sh. Find the payload through the
# launcher link, so neither the current directory nor the unpacked zip matters.
set -euo pipefail
umask 077
unset CDPATH

fail() { printf '%s\n' "$*" >&2; exit 1; }
usage() {
    printf '%s\n' '使い方' \
        '  fuzukue                         チャットを選んで起動' \
        '  fuzukue --demo                  デモで起動' \
        '  fuzukue --codex                 この端末の Codex CLI を使用' \
        '  fuzukue --github-login          GitHub CLI でログイン' \
        '  fuzukue --connect IP:PORT [--tls DIR]  起動済みの v3 に接続'
    if [[ $OSTYPE == linux* ]]; then
        echo 'Windows から両方の作業先を開くには、Windows 版で［Windows + WSL］を選びます。'
    fi
}
case ${1-} in
    --help|-h) usage; exit 0 ;;
    --demo|--codex|--github-login) (( $# == 1 )) || { usage >&2; exit 2; } ;;
    --connect) [[ -n ${2-} ]] || { usage >&2; exit 2; } ;;
    *) (( $# == 0 )) || { usage >&2; exit 2; } ;;
esac
[[ ${HOME:-} == /* && $HOME != / ]] || fail 'ホームディレクトリを確認してください。'

if [[ $OSTYPE == darwin* ]]; then
    data=$(cd -P "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    bin="$data/../MacOS"
    home="$HOME/Library/Application Support/Fuzukue-v3"
else
    self=$(readlink -f -- "${BASH_SOURCE[0]}")
    data=$(cd -P -- "$(dirname -- "$self")/.." && pwd)
    bin="$data/linux"
    home="$HOME/.local/share/fuzukue-v3"
fi
if [[ ${1-} == --github-login ]]; then
    exec "$bin/fuzukue-v3-client" --github-login
fi
export FUZUKUE_YUMARK_APP="$bin/yumark-app"
export FUZUKUE_YUMARK_CANVAS="$bin/yumark_canvas"
export YUMARK_FONTS="$data/fonts"
for program in fuzukue-v3-client fuzukue-v3-server yumark-app yumark_canvas; do
    [[ -x "$bin/$program" ]] || fail "実行ファイルが見つかりません。配布物を再度確認してください。"
done

# An explicit remote connection must not start a second server or seed files.
profile="$home/client"
if [[ ${1-} == --connect ]]; then
    exec "$bin/fuzukue-v3-client" --profile "$profile" "$@"
fi

case ${1-} in
    --demo) backend=--demo ;;
    --codex) backend=--local-codex ;;
    *)
        available=$("$bin/fuzukue-v3-server" --check-codex)
        choice=$("$bin/fuzukue-v3-client" --choose-chat "$available")
        case "$choice" in
            FUZUKUE_CHAT=codex) [[ $available == local ]] || exit 1; backend=--local-codex ;;
            FUZUKUE_CHAT=demo) backend=--demo ;;
            '') exit 0 ;;
            *) fail 'チャットの選択を確認できませんでした。' ;;
        esac ;;
esac

# Match the workspace and one-time seeding convention of demo-v3-wsl.sh.
run="${FUZUKUE_V3_WSL_DEMO_ROOT:-$home/desk}"
[[ $run == /* && $run != / ]] || fail '原稿の保存先には絶対パスを指定してください。'
seed_example() {
    # Do not replace a manuscript, including one left by a partial first run.
    [[ -e "$2" || -L "$2" ]] || (set -C; cat -- "$1" >"$2")
}
mkdir -p -- "$run/documents" "$run/course"
if [[ ! -e "$run/examples-ready" && ! -L "$run/examples-ready" ]]; then
    mkdir -p -- "$run/documents/数学"
    seed_example "$data/examples/yumark_structure/main.yu" "$run/documents/数学/月までの距離.yu"
    seed_example "$data/examples/yumark_slides/main.yu" "$run/course/曲線.yu"
    touch -- "$run/examples-ready"
fi
printf '原稿の保存先  %s\n' "$run" >&2
set --
if [[ -f "$run/documents/数学/月までの距離.yu" ]]; then
    set -- --file "原稿/数学/月までの距離.yu"
fi

# Only the child that announced the random loopback port belongs to this run.
ready=$(mktemp "$run/.listen.XXXXXXXXXX")
server_pid=
client_pid=
finish() {
    for pid in "$client_pid" "$server_pid"; do
        if [[ -n $pid ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -f -- "$ready"
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
"$bin/fuzukue-v3-server" --desktop --root "$run/documents" --folder "講義=$run/course" \
    --home "$run/server" "$backend" --listen 127.0.0.1:0 </dev/null >"$ready" &
server_pid=$!
line=
for ((i = 0; i < 300; i++)); do
    if IFS= read -r line <"$ready"; then break; fi
    kill -0 "$server_pid" 2>/dev/null || break
    sleep 0.1
done
if [[ ! $line =~ ^LISTEN\ (127\.0\.0\.1:[0-9]+)\ ([a-f0-9]{32})$ ]]; then
    fail 'サーバーを起動できません。同じ作業先を使用中の fuzukue があれば、そちらを閉じてから起動してください。'
fi
address=${BASH_REMATCH[1]}
rm -f -- "$ready"
FUZUKUE_DESKTOP="$address=${BASH_REMATCH[2]}" "$bin/fuzukue-v3-client" --profile "$profile" --connect "$address" "$@" &
client_pid=$!
status=0
wait "$client_pid" || status=$?
client_pid=
exit "$status"
