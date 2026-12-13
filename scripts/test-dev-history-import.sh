#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
target=${CARGO_TARGET_DIR:-target}
cargo build --locked --offline -p fuzukue-server --features dev-history-import \
    --bin fuzukue-server --bin dev-history-import --target-dir "$target"
cargo test --locked --offline -p fuzukue-server --features dev-history-import \
    --lib staged_fonts_load_with_client_preferences --target-dir "$target"
python3 -IB scripts/test-dev-history-handoff.py
python3 -I scripts/test-dev-history-import.py "$target/debug"
