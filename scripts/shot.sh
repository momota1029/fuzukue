#!/usr/bin/env bash
# Preserve the v3 switch used by existing scenarios.
set -euo pipefail
if [[ ${1:-} == --tex-review ]]; then
    [[ $# == 3 && -f $2 && $3 == *.png ]] || {
        echo 'usage: scripts/shot.sh --tex-review REVIEW.html NEW.png' >&2
        exit 2
    }
    # Load a local review with a temporary profile, separate from the user's browser.
    umask 077
    scratch=$(mktemp -d)
    trap 'python3 -c "import shutil,sys; shutil.rmtree(sys.argv[1])" "$scratch"' EXIT
    url=$(python3 -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).resolve().as_uri())' "$2")
    "${CHROMIUM:-chromium}" --headless --no-first-run --disable-background-networking \
        --disable-extensions --disable-gpu --user-data-dir="$scratch/profile" \
        --window-size=1360,866 --virtual-time-budget=2000 --screenshot="$scratch/review.png" "$url"
    test -s "$scratch/review.png"
    (set -C; cat "$scratch/review.png" > "$3")
    exit 0
fi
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
