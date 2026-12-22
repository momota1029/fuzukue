#!/bin/bash
# Keep the original project out of the server's workspace.
set -euo pipefail
here=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
work="$HOME/Fuzukue TeX"
# macOS /bin/bash 3.2 scans apostrophes in a here-document inside $().
# Keep AppleScript outside command substitution, including its possessives.
choose_entries() {
    osascript - "$1" <<'APPLESCRIPT'
on run argv
    set baseFolder to (POSIX file (item 1 of argv)) as alias
    set sources to choose file with prompt "このフォルダ以下のメインの .tex を選んでください。複数選べます。" default location baseFolder with multiple selections allowed
    set paths to {}
    repeat with f in sources
        set p to POSIX path of f
        if p contains linefeed or p contains return then error "改行を含む名前は選択できません。"
        set end of paths to p
    end repeat
    set AppleScript's text item delimiters to linefeed
    return paths as text
end run
APPLESCRIPT
}
if ! command -v python3 >/dev/null 2>&1; then
    echo "この起動方法には Python 3.9 以降が必要です。" >&2
    exit 1
fi
discover=false
if [[ ${1-} == --discover ]]; then
    discover=true
    shift
    if [[ -e "$work" || -L "$work" ]]; then
        work="$HOME/Fuzukue TeX $(date +%Y%m%d-%H%M%S)"
    fi
fi
if [[ $# -gt 0 && ( $# -ne 1 || ${1-} != --check ) ]]; then
    echo "TeXを移行.command [--discover] [--check]" >&2
    exit 2
fi
if [[ -e "$work" || -L "$work" ]]; then
    action=$(osascript -e 'button returned of (display dialog "TeX の移行用コピーを開きます。" buttons {"別のコピーを開く", "新しく移行", "最初のコピーを開く"} default button 3)')
    case "$action" in
        "新しく移行") work="$HOME/Fuzukue TeX $(date +%Y%m%d-%H%M%S)" ;;
        "別のコピーを開く") work=$(osascript -e 'POSIX path of (choose folder with prompt "以前作った Fuzukue TeX フォルダを選んでください。")') ;;
        "最初のコピーを開く") ;;
        *) exit 1 ;;
    esac
fi
if [[ ! -e "$work" && ! -L "$work" ]]; then
    root=$(osascript -e 'POSIX path of (choose folder with prompt "原稿と画像・マクロを含むフォルダを選びます。元のファイルは変更しません。")')
    [[ -n "$root" ]]
    set -- "$@" --new "$root"
    if [[ $discover == true ]]; then
        set -- "$@" --discover
    else
        filenames=$(choose_entries "$root")
        [[ -n "$filenames" ]]
        while IFS= read -r file; do
            set -- "$@" --entry "$file"
        done <<< "$filenames"
    fi
fi
exec python3 -I "$here/diagnose-v3-migration.py" --app "$here/Fuzukue v3.app" "$@" "$work"
