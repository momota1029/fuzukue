#!/usr/bin/env bash
# Synthetic fixtures only. The optional repair log contains blind IDs and seconds.
set -euo pipefail
cd -- "${BASH_SOURCE[0]%/*}/.."
export RUST_FONTCONFIG_DLOPEN=1 CARGO_NET_OFFLINE=true
target=$(bash scripts/worker-cargo.sh --target-path)
mkdir -p "$target"
out=${1:-$(mktemp -d "$target/textbook.XXXXXXXX")}
umask 077
FUZUKUE_TEXTBOOK_TRIAL=$(realpath -m "$out")
export FUZUKUE_TEXTBOOK_TRIAL
export FUZUKUE_TEXTBOOK_SEED=${2:-tides-v1}
unset FUZUKUE_TEXTBOOK_REPAIRS
if [[ -n ${3:-} ]]; then
    FUZUKUE_TEXTBOOK_REPAIRS=$(realpath -e "$3")
    export FUZUKUE_TEXTBOOK_REPAIRS
fi
links=$(mktemp -d)
trap 'rm -rf -- "$links"' EXIT
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    ln -s "$(realpath -e "$(cc -print-file-name="$name.${entry#*:}")")" "$links/$name"
done
export LIBRARY_PATH="$links${LIBRARY_PATH:+:$LIBRARY_PATH}"
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml \
    --features headless-shot --bin fuzukue-client -- research::plan:: research::sources:: document_content::
test -s "$out/review.json"
test -s "$out/operator.json"
printf 'Synthetic blind review in %s/review.json\nKeep operator.json private until review is complete.\n' "$out"
bash scripts/worker-cargo.sh test --locked -p fuzukue-cards --lib course::
bash scripts/worker-cargo.sh test --locked -p fuzukue-i18n --lib
