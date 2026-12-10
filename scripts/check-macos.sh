#!/usr/bin/env bash
# Unverified on macOS because a macOS test environment is unavailable.
set -euo pipefail
exec bash "${BASH_SOURCE[0]%/*}/check.sh" "$@"
