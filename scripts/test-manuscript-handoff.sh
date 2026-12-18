#!/usr/bin/env bash
# Isolated Linux regression suite. No real conversations or model provider.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${1:-$(mktemp -d "$target/manuscript-handoff.XXXXXXXX")}
printf 'Manuscript captures in %s\n' "$out"
# The test binary needs the same runtime soname aliases as shot.sh.
links=$(mktemp -d)
trap 'rm -rf -- "$links"' EXIT
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    ln -s "$(realpath -e "$(cc -print-file-name="$name.${entry#*:}")")" "$links/$name"
done
export LIBRARY_PATH="$links${LIBRARY_PATH:+:$LIBRARY_PATH}"
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml \
    --features headless-shot --bin fuzukue-client -- manuscript_comments:: research:: rich_document::tex::tests
bash scripts/worker-cargo.sh test --locked -p fuzukue-server --lib research::
bash scripts/worker-cargo.sh test --locked -p fuzukue-server-protocol --test research_desk --test source_reference
bash scripts/worker-cargo.sh test --locked -p fuzukue-i18n --lib
for lang in ja en; do
    export FUZUKUE_HARNESS_LANG=$lang
    FUZUKUE_SHOT_MANUSCRIPT_COMMENTS=1 bash scripts/shot.sh --fuzukue-client-editor "$out/$lang/editor"
    for path in proof explore; do
        bash scripts/shot.sh "--research-desk-$path" "$out/$lang/$path"
    done
done
