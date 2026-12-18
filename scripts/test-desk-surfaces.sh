#!/usr/bin/env bash
# In a shared Linux build, with shot.sh's disposable server and profile.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
unset FUZUKUE_ENVIRONMENT_ROUTES
export CARGO_NET_OFFLINE=true RUST_FONTCONFIG_DLOPEN=1
stage=${1:-after}
[[ $stage == before || $stage == after ]] || exit 2
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${2:-$(mktemp -d "$target/desk-$stage.XXXXXXXX")}
printf 'Desktop %s captures in %s\n' "$stage" "$out"
screens=(menu chat scope settings search empty error roots listing)
if [[ $stage == after ]]; then
    screens+=(folder-empty folder-error)
fi
for lang in ja en; do
    FUZUKUE_HARNESS_LANG=$lang FUZUKUE_SHOT_FILES=1 FUZUKUE_SHOT_DESKTOP=$stage \
        bash scripts/shot.sh --fuzukue-client "$out/$lang"
    for screen in "${screens[@]}"; do
        for variant in light dark narrow-light narrow-dark; do
            path="$out/$lang/workspace-$screen-$variant.png"
            [[ -s $path ]] || { echo "Missing $path" >&2; exit 1; }
            echo "$path"
        done
    done
    if [[ $stage == after ]]; then
        for screen in chats reading; do
            path="$out/$lang/workspace-$screen.png"
            [[ -s $path ]] || { echo "Missing $path" >&2; exit 1; }
            echo "$path"
        done
    fi
done
if [[ $stage == after ]]; then
    # Exercise the + menu's touch submenu, creation forms, right pane and fonts.
    FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client-folder-actions "$out/folders"
    FUZUKUE_HARNESS_LANG=en FUZUKUE_SHOT_FILES=1 \
        bash scripts/shot.sh --fuzukue-client "$out/files"
    # Includes spatial checks, unsaved chapters, PDF anchors, sidebar resizing,
    # Ctrl+Tab, IME and the client and translation unit tests.
    bash scripts/test-workspace-navigation.sh "$out/navigation"
fi
