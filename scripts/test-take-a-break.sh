#!/usr/bin/env bash
# Synthetic offline checks for ordinary chat and the Research Desk conversation.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${1:-$(mktemp -d "$target/take-a-break.XXXXXXXX")}
printf 'Take a break captures in %s\n' "$out"
links=$(mktemp -d)
trap 'rm -rf -- "$links"' EXIT
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    ln -s "$(realpath -e "$(cc -print-file-name="$name.${entry#*:}")")" "$links/$name"
done
export LIBRARY_PATH="$links${LIBRARY_PATH:+:$LIBRARY_PATH}"
bash scripts/worker-cargo.sh test --locked -p fuzukue-server --lib -- research:: take_break prompt_context:: development_chat store::todos:: store::jobs::
bash scripts/worker-cargo.sh test --locked -p fuzukue-i18n --lib
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml \
    --features headless-shot --bin fuzukue-client -- research:: transcript:: navigation:: inline_progress:: work_pane::
for lang in ja en; do
    FUZUKUE_HARNESS_LANG=$lang bash scripts/shot.sh --development-chat "$out/$lang"
    FUZUKUE_HARNESS_LANG=$lang bash scripts/shot.sh --take-a-break "$out/$lang"
done
