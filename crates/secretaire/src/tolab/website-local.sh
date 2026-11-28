#!/usr/bin/env bash
set -euo pipefail

# Run from website/ in the migrated workspace with the prepared offline cache.
export CARGO_HOME="$PWD/.temp/cargo-home"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-.temp/target}"
cargo_args=(--locked --offline --manifest-path generator/Cargo.toml)
case "${1:-}" in
    check)
        cargo test "${cargo_args[@]}"
        ;;
    build|preview)
        mkdir -p .temp
        output="$(mktemp -d ".temp/$1.XXXXXXXX")/site"
        cargo run "${cargo_args[@]}" -- preview "$output"
        test -f "$output/index.html"
        printf 'Site: website/%s\n' "$output"
        if [[ "$1" == preview ]]; then
            printf 'From the workspace root: python3 -m http.server 8765 --bind 127.0.0.1 --directory website/%s\n' "$output"
        fi
        ;;
    *)
        printf 'Usage: bash scripts/fuzukue-local.sh check|build|preview\n' >&2
        exit 2
        ;;
esac
