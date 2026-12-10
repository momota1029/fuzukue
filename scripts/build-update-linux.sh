#!/usr/bin/env bash
set -euo pipefail

source_mode=false
if [[ ${1:-} == --source ]]; then
    source_mode=true
    shift
fi
if [[ $# -ne 4 ]]; then
    echo "usage: $0 [--source] REPOSITORY_OR_SOURCE REVISION BUILD_ROOT RELEASE_TOOL" >&2
    exit 2
fi
repo=$(realpath -- "$1")
if $source_mode; then
    revision=$2
    [[ $revision =~ ^[0-9a-f]{40}$ ]]
else
    revision=$(git -C "$repo" rev-parse --verify "$2^{commit}")
    git -C "$repo" rev-list --first-parent refs/heads/main | grep -Fx "$revision" >/dev/null
fi
mkdir -p -- "$3"
root=$(realpath -- "$3")
release_tool=$4

mkdir -p -- "$root/tmp" "$root/link"
export TMPDIR="$root/tmp" TMP="$root/tmp" TEMP="$root/tmp"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" CARGO_INCREMENTAL=0
export RUST_FONTCONFIG_DLOPEN=1 FUZUKUE_CLIENT_BUILD_ID="$revision"
for library in libxcb libxkbcommon libxkbcommon-x11; do
    soname="$library.so.1"
    if [[ $library == libxkbcommon* ]]; then soname="$library.so.0"; fi
    versioned=
    if command -v ldconfig >/dev/null; then
        versioned=$(ldconfig -p | awk -v name="$soname" '$1 == name && /x86-64/ && !found { print $NF; found=1 }')
    fi
    if [[ -z $versioned ]]; then
        # The WSL Toryo job mounts the system libraries without the host ldconfig cache.
        for directory in /usr/lib/x86_64-linux-gnu /lib/x86_64-linux-gnu /usr/lib64 /usr/lib; do
            if [[ -f $directory/$soname ]]; then
                versioned="$directory/$soname"
                break
            fi
        done
    fi
    if [[ -n $versioned ]]; then ln -sf -- "$versioned" "$root/link/$library.so"; fi
done
export LIBRARY_PATH="$root/link${LIBRARY_PATH:+:$LIBRARY_PATH}"

if $source_mode; then
    source=$repo
else
    source=$(mktemp -d "$root/source.XXXXXXXX")
    trap 'result=$?; if (( result == 0 )); then rm -rf -- "$source"; else echo "Build source retained at $source" >&2; fi' EXIT
    git -C "$repo" archive "$revision" | tar -x -C "$source"
fi
# TODO: Run bash "$source/scripts/check.sh" here once the build sandbox
# supports the server test harness and the cold debug build cost is measured.
cargo build --locked --offline --release --manifest-path "$source/Cargo.toml" \
    -p fuzukue-server -p fuzukue-git-watch -p toryo-core --bins
cargo build --locked --offline --release --manifest-path "$source/crates/fuzukue/Cargo.toml" \
    --features fuzukue-client --bin fuzukue-client
"$release_tool" package "$source" "$revision" "$CARGO_TARGET_DIR/release" "$root/linux-x64-$revision"
client="$root/linux-x64-$revision/artifacts/client/linux-x64/fuzukue-client"
if [[ $("$client" --build-id) != "$revision" ]] || ! grep -aFq -- "$revision" "$client"; then
    echo "Packaged client build ID does not match $revision" >&2
    exit 1
fi
if $source_mode; then
    for binary in server/fuzukue-server toryo/toryo toryo/toryo-server; do
        packed="$root/linux-x64-$revision/artifacts/${binary%/*}/linux-x64/${binary##*/}"
        if [[ $("$packed" --build-id) != "$revision" ]]; then
            echo "Packaged ${binary##*/} build ID does not match $revision" >&2
            exit 1
        fi
    done
fi
