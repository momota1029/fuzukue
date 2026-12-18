#!/usr/bin/env bash
# Disposable loopback server, Toryo workspace and connection profile only.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
unset FUZUKUE_ENVIRONMENT_ROUTES
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${1:-$(mktemp -d "$target/workspace-entry.XXXXXXXX")}
printf 'Workspace entry captures in %s\n' "$out"
links=$(mktemp -d)
trap 'rm -rf -- "$links"' EXIT
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    ln -s "$(realpath -e "$(cc -print-file-name="$name.${entry#*:}")")" "$links/$name"
done
export LIBRARY_PATH="$links${LIBRARY_PATH:+:$LIBRARY_PATH}"
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml \
    --features headless-shot --bin fuzukue-client -- document_browser:: connections:: navigation:: files_tab::location:: research::view::home::
bash scripts/worker-cargo.sh test --locked -p fuzukue-i18n --lib
bash scripts/worker-cargo.sh test --locked -p fuzukue-server --lib -- dogfood_reference_folder_bookmarks
for lang in ja en; do
    export FUZUKUE_HARNESS_LANG=$lang
    FUZUKUE_SHOT_WORKSPACE_ENTRY=1 bash scripts/shot.sh --fuzukue-client-folder-actions "$out/$lang"
    FUZUKUE_SHOT_CONNECTION_PICKER=1 bash scripts/shot.sh --fuzukue-client "$out/$lang"
done
