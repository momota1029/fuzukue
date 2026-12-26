#!/usr/bin/env bash
# Preserve the v3 switch used by existing scenarios.
set -euo pipefail
if [[ ${1:-} == --windows-setup ]]; then
    [[ $# == 3 ]] || { echo 'usage: scripts/shot.sh --windows-setup SETUP.exe OUT_DIR' >&2; exit 2; }
    # WPF is Windows-only. From WSL, render the packaged controls offscreen
    # without opening the wizard or installing to the user's profile.
    mkdir -p -- "$3"
    exec /mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe -NoProfile -STA -NonInteractive \
        -File "$(wslpath -w "$(realpath "$(dirname "$0")/test-v3-setup.ps1")")" \
        -Setup "$(wslpath -w "$(realpath "$2")")" -Snapshot "$(wslpath -w "$(realpath "$3")")"
fi
if [[ ${1:-} == --fuzukue-v3 ]]; then shift; fi
exec bash "$(dirname "$0")/shot-v3.sh" "$@"
