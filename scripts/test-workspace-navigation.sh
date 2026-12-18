#!/usr/bin/env bash
# Run inside a Linux shared build with loopback enabled. Only synthetic data.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${1:-$(mktemp -d "$target/workspace-navigation.XXXXXXXX")}
printf 'Workspace captures in %s\n' "$out"
links=$(mktemp -d)
trap 'rm -rf -- "$links"' EXIT
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    ln -s "$(realpath -e "$(cc -print-file-name="$name.${entry#*:}")")" "$links/$name"
done
export LIBRARY_PATH="$links${LIBRARY_PATH:+:$LIBRARY_PATH}"
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml \
    --features headless-shot --bin fuzukue-client -- navigation:: sidebar:: tabs:: research:: files_tab:: chat_settings:: history_pages::
bash scripts/worker-cargo.sh test --locked -p fuzukue-i18n --lib
for lang in ja en; do
    FUZUKUE_HARNESS_LANG=$lang bash scripts/shot.sh --workspace-navigation "$out/$lang"
done
bash scripts/shot.sh --fuzukue-client-tabs "$out/tabs"
bash scripts/shot.sh tests/shots/sidebar.json "$out/sidebar"
