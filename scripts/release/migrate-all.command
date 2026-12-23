#!/bin/bash
set -euo pipefail
here=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
exec "$here/TeXを移行.command" --discover "$@"
