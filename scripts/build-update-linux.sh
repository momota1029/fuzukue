#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 4 ]]; then
    echo "usage: $0 REPOSITORY REVISION BUILD_ROOT TORYO" >&2
    exit 2
fi
repo=$(realpath -- "$1")
revision=$(git -C "$repo" rev-parse --verify "$2^{commit}")
mkdir -p -- "$3"
root=$(realpath -- "$3")
toryo=$(realpath -- "$4")
git -C "$repo" rev-list --first-parent refs/heads/main | grep -Fx "$revision" >/dev/null

mkdir -p -- "$root/tmp" "$root/link"
export TMPDIR="$root/tmp" TMP="$root/tmp" TEMP="$root/tmp"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" CARGO_INCREMENTAL=0
export RUST_FONTCONFIG_DLOPEN=1 FUZUKUE_CLIENT_BUILD_ID="$revision"
for library in libxcb libxkbcommon libxkbcommon-x11; do
    soname="$library.so.1"
    if [[ $library == libxkbcommon* ]]; then soname="$library.so.0"; fi
    versioned=$(ldconfig -p | awk -v name="$soname" '$1 == name && /x86-64/ && !found { print $NF; found=1 }')
    if [[ -n $versioned ]]; then ln -sf -- "$versioned" "$root/link/$library.so"; fi
done
export LIBRARY_PATH="$root/link${LIBRARY_PATH:+:$LIBRARY_PATH}"

source=$(mktemp -d "$root/source.XXXXXXXX")
trap 'result=$?; if (( result == 0 )); then rm -rf -- "$source"; else echo "Build source retained at $source" >&2; fi' EXIT
git -C "$repo" archive "$revision" | tar -x -C "$source"
cargo build --locked --offline --release --manifest-path "$source/Cargo.toml" \
    -p fuzukue-server -p fuzukue-git-watch -p toryo-core --bins
cargo build --locked --offline --release --manifest-path "$source/crates/fuzukue/Cargo.toml" \
    --features fuzukue-client --bin fuzukue-client
"$toryo" update package "$source" "$revision" "$CARGO_TARGET_DIR/release" "$root/linux-x64-$revision"
client="$root/linux-x64-$revision/artifacts/client/linux-x64/fuzukue-client"
if [[ $("$client" --build-id) != "$revision" ]] || ! grep -aFq -- "$revision" "$client"; then
    echo "Packaged client build ID does not match $revision" >&2
    exit 1
fi
