#!/usr/bin/env bash
# Measure generated Markdown and LaTeX buffers in fresh Xvfb client processes.
set -euo pipefail

root=$(realpath "$(dirname "${BASH_SOURCE[0]}")/..")
output=$(realpath -m "${1:-$root/target/sudare-benchmark}")
mkdir -p "$output"
scenario=$(mktemp "${TMPDIR:-/tmp}/sudare-bench.XXXXXXXX")
trap 'rm -f "$scenario"' EXIT

for markdown in true false; do
    syntax=latex
    if [[ $markdown == true ]]; then syntax=markdown; fi
    for kib in 100 500 2048 10240; do
        printf '{"steps":[{"action":"size","width":1280,"height":860},{"action":"theme","theme":"light"},{"action":"connect"},{"action":"wait_event","event":"chat_capabilities"},{"action":"wait","ms":350},{"action":"benchmark_editor","bytes":%d,"markdown":%s}]}\n' \
            "$((kib * 1024))" "$markdown" > "$scenario"
        FUZUKUE_SHOT_CLIENT_LOG="$output/$syntax-$kib.log" \
            bash "$root/scripts/shot.sh" "$root/examples/lab" "$scenario" "$output"
        rg '^SUDARE_EDITOR_BENCH ' "$output/$syntax-$kib.log"
    done
done

printf '{"steps":[{"action":"size","width":1280,"height":860},{"action":"theme","theme":"light"},{"action":"connect"},{"action":"benchmark_editor_formulas"}]}\n' > "$scenario"
FUZUKUE_SHOT_CLIENT_LOG="$output/formulas.log" \
    bash "$root/scripts/shot.sh" "$root/examples/lab" "$scenario" "$output"
rg '^SUDARE_FORMULA_BENCH ' "$output/formulas.log"
