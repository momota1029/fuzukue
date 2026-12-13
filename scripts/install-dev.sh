#!/bin/sh
# Shared installer owns desktop registration and first launch on all platforms.
set -eu
if ! command -v python3 >/dev/null 2>&1 || ! python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 11))'; then
    echo 'Install Python 3.11 or newer and make python3 available on PATH.' >&2
    exit 1
fi
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
here=$(CDPATH= cd -P "$(dirname "$0")" && pwd)
exec python3 -I "$here/dev-self-build.py" --install "$@"
