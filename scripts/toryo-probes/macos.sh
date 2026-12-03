#!/bin/bash
set -euo pipefail
umask 077

case "${1:-}:$#" in
    :0) mode=seatbelt ;;
    --control-only:1) mode=control ;;
    *) echo "Usage: bash $0 [--control-only]" >&2; exit 2 ;;
esac

source_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
if [[ $mode == seatbelt ]]; then
    if [[ $(uname -s) != Darwin || ! -x /usr/bin/sandbox-exec ]]; then
        echo "Seatbelt probe requires macOS with /usr/bin/sandbox-exec" >&2
        exit 1
    fi
    compiler=(/usr/bin/xcrun --sdk macosx clang)
    sw_vers
    "${compiler[@]}" --version
    printf 'macOS SDK version: '
    /usr/bin/xcrun --sdk macosx --show-sdk-version
else
    compiler=("${CC:-cc}")
fi
uname -smr

temp_base=$(CDPATH='' cd -- "${TMPDIR:-/tmp}" && pwd -P)
root=$(mktemp -d "$temp_base/toryo.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/scratch"
printf 'fixture\n' > "$root/input"
printf 'fixture\n' > "$root/outside"
printf 'invalid synthetic credential\n' > "$root/credential"
ln -s "$root/outside" "$root/scratch/link"
# Build outside Seatbelt. A relative compiler temp path also supports roots containing '%'.
cd -- "$root"
TMPDIR=. TMP=. TEMP=. "${compiler[@]}" -std=c11 -Wall -Wextra -Werror -pedantic \
    "$source_dir/macos.c" -o probe
"$root/probe" control "$root"

if [[ $mode == seatbelt ]]; then
    printf 'Fixture dynamic dependencies\n'
    /usr/bin/otool -L "$root/probe"
    profile="$source_dir/macos.sb"
    bash "$source_dir/macos-launch-diagnostic.sh" "$root" "$source_dir"
    launch() {
        /usr/bin/env -i PATH=/usr/bin:/bin TORYO_PROBE_ALLOWED=visible \
            /usr/bin/sandbox-exec -D "ROOT=$root" -D "OMIT=$1" -f "$profile" \
            "$root/probe" launch
    }
    printf 'Launch with all candidate rules\n'
    launch none
    missing_exec_blocked=0
    for variant in exec exec-only fixture-read fixture-map dyld-read dyld-map loader-sysctl; do
        if launch "$variant"; then
            printf 'Launch variant %s: entered fixture\n' "$variant"
        else
            printf 'Launch variant %s: failed (exit=%d)\n' "$variant" "$?"
            if [[ $variant == exec ]]; then
                missing_exec_blocked=1
            fi
        fi
    done
    "$root/probe" seatbelt "$root" "$profile"
    if [[ $missing_exec_blocked == 0 ]]; then
        echo "Fixture unexpectedly entered without its process-exec rule" >&2
        exit 1
    fi
fi
