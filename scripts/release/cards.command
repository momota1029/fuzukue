#!/bin/sh
# The application, helper and card files stay outside the source checkout.
set -eu
here=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
work="$HOME/Fuzukue Cards"
if ! command -v python3 >/dev/null 2>&1; then
    echo "この起動方法には Python 3.9 以降が必要です。" >&2
    exit 1
fi
if [ "$#" -gt 0 ] && { [ "$#" -ne 1 ] || [ "$1" != "--check" ]; }; then
    echo "カードを編集.command [--check]" >&2
    exit 2
fi
if [ ! -e "$work" ] && [ ! -L "$work" ]; then
    source=$(osascript -e 'POSIX path of (choose folder with prompt "初回だけ、複製する執筆原稿のフォルダを選んでください。元のファイルは変更しません。")')
    [ -n "$source" ] || exit 1
    set -- "$@" --new "$source"
fi
exec python3 -I "$here/open-v3-card-copy.py" --app "$here/Fuzukue v3.app" "$@" "$work"
