#!/bin/sh
# Build a standalone macOS Dev launcher. Never modify a running installation.
set -eu
[ "$(uname -s)" = Darwin ] || { echo 'macOS only' >&2; exit 1; }
[ "$#" -eq 1 ] || { echo "Usage: $0 NEW_FILE" >&2; exit 2; }
case "$1" in /*) target=$1;; *) target=$PWD/$1;; esac
umask 077
stage=$(mktemp -d "$(dirname "$target")/.launcher.XXXXXXXX")
trap 'rm -f "$stage/launcher"; rmdir "$stage"' EXIT
clang -O2 -Wall -Wextra -Werror -fobjc-arc -framework Foundation \
    "$(dirname "$0")/dev-research-harness.m" -o "$stage/launcher"
codesign --force --sign - "$stage/launcher"
codesign --verify "$stage/launcher"
[ ! -d "$target" ] && [ ! -L "$target" ] || exit 1
ln "$stage/launcher" "$target"
