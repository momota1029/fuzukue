#!/usr/bin/env bash
# Preserve the v3 switch used by existing scenarios.
set -euo pipefail
if [[ ${1:-} == --fuzukue-v3 ]]; then shift; fi
exec bash "$(dirname "$0")/shot-v3.sh" "$@"
