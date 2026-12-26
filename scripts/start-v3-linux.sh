#!/usr/bin/env bash
# Installed as data/scripts/start-v3-linux.sh. Find the payload through the
# launcher link, so neither the current directory nor the unpacked zip matters.
set -euo pipefail
umask 077
unset CDPATH
export FUZUKUE_SUPERVISOR_PID=$$

fail() { printf '%s\n' "$*" >&2; exit 1; }
usage() {
    printf '%s\n' '使い方' \
        '  fuzukue                         前回の環境で起動（初回は選択）' \
        '  fuzukue --demo                  デモで起動' \
        '  fuzukue --codex                 この端末の Codex CLI を使用' \
        '  fuzukue --agents                対話で AI の接続先を選択' \
        '  fuzukue --github-login          GitHub CLI でログイン' \
        '  fuzukue --connect IP:PORT [--tls DIR]  起動済みの v3 に接続'
    if [[ $OSTYPE == linux* ]]; then
        echo 'Windows から両方の作業先を開くには、Windows 版で［Windows + WSL］を選びます。'
    fi
}
case ${1-} in
    --help|-h) usage; exit 0 ;;
    --demo|--codex|--agents|--github-login) (( $# == 1 )) || { usage >&2; exit 2; } ;;
    --connect) [[ -n ${2-} ]] || { usage >&2; exit 2; } ;;
    *) (( $# == 0 )) || { usage >&2; exit 2; } ;;
esac
[[ ${HOME:-} == /* && $HOME != / ]] || fail 'ホームディレクトリを確認してください。'

if [[ $OSTYPE == darwin* ]]; then
    data=$(cd -P "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
    bin="$data/../MacOS"
    client=fuzukue
    home="$HOME/Library/Application Support/Fuzukue-v3"
else
    self=$(readlink -f -- "${BASH_SOURCE[0]}")
    data=$(cd -P -- "$(dirname -- "$self")/.." && pwd)
    bin="$data/linux"
    client=fuzukue-v3-client
    home="$HOME/.local/share/fuzukue-v3"
fi
if [[ ${1-} == --github-login ]]; then
    exec "$bin/$client" --github-login
fi
export FUZUKUE_YUMARK_APP="$bin/yumark-app"
export FUZUKUE_YUMARK_CANVAS="$bin/yumark_canvas"
export YUMARK_FONTS="$data/fonts"
for program in "$client" fuzukue-v3-server yumark-app yumark_canvas; do
    [[ -x "$bin/$program" ]] || fail "実行ファイルが見つかりません。配布物を再度確認してください。"
done

# An explicit remote connection must not start a second server or seed files.
profile="$home/client"
export FUZUKUE_YUMARK_EXAMPLES="$data/examples"
if [[ ${1-} == --connect ]]; then
    exec "$bin/$client" --profile "$profile" "$@"
fi

remember=
case ${1-} in
    --demo) backend=--demo ;;
    --codex) backend=--local-codex ;;
    --agents) backend=--agents ;;
    *)
        available=$("$bin/fuzukue-v3-server" --check-agents --home "${FUZUKUE_V3_WSL_DEMO_ROOT:-$home/desk}/server")
        choice=$("$bin/$client" --profile "$profile" --choose-chat "$available")
        case "$choice" in
            FUZUKUE_CHAT=codex) [[ $available == local ]] || exit 1; backend=--agents ;;
            FUZUKUE_CHAT=demo) backend=--demo ;;
            '') exit 0 ;;
            *) fail 'チャットの選択を確認できませんでした。' ;;
        esac
        remember=${choice#FUZUKUE_CHAT=} ;;
esac

# Match the workspace location of demo-v3-wsl.sh.
run="${FUZUKUE_V3_WSL_DEMO_ROOT:-$home/desk}"
[[ $run == /* && $run != / ]] || fail '原稿の保存先には絶対パスを指定してください。'
mkdir -p -- "$run/documents"
# Retain the old course alias for installations with files saved there.
folders=(--root "$run/documents")
if [[ -d "$run/course" ]]; then folders+=(--folder "講義=$run/course"); fi
printf '原稿の保存先  %s\n' "$run/documents" >&2
# The macOS system Bash treats an empty array as unbound under set -u.
set --
if [[ -n $remember ]]; then set -- --remember-start "$remember"; fi

# The server can be shared with another launch, including Windows + WSL.
ready=$(mktemp "$run/.listen.XXXXXXXXXX")
server_pid=
client_pid=
finish() {
    if [[ -n $client_pid ]]; then
        kill "$client_pid" 2>/dev/null || true
        wait "$client_pid" 2>/dev/null || true
    fi
    rm -f -- "$ready"
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
"$bin/fuzukue-v3-server" --desktop --reuse "${folders[@]}" \
    --home "$run/server" "$backend" --listen 127.0.0.1:0 </dev/null >"$ready" &
server_pid=$!
line=
for ((i = 0; i < 300; i++)); do
    if IFS= read -r line <"$ready"; then break; fi
    kill -0 "$server_pid" 2>/dev/null || break
    sleep 0.1
done
if [[ $line =~ ^LISTEN\ (127\.0\.0\.1:[0-9]+)\ ([a-f0-9]{32})$ ]]; then
    address=${BASH_REMATCH[1]}
    export FUZUKUE_DESKTOP="$address=${BASH_REMATCH[2]}"
elif [[ $line =~ ^CONNECT\ (127\.0\.0\.1:[0-9]+)\ plain$ ]]; then
    address=${BASH_REMATCH[1]}
    unset FUZUKUE_DESKTOP
else
    fail 'サーバーを開けません。独立サーバーの接続先を指定するには --connect を使ってください。'
fi
rm -f -- "$ready"
"$bin/$client" --profile "$profile" --connect "$address" "$@" &
client_pid=$!
status=0
wait "$client_pid" || status=$?
client_pid=
exit "$status"
