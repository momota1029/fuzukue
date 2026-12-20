#!/usr/bin/env bash
# The desktop has its own workspace and lockfile for the GPUI patches.
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/worker-cargo.sh test --locked --workspace
RUST_FONTCONFIG_DLOPEN=1 bash scripts/worker-cargo.sh check --locked --manifest-path crates/fuzukue/Cargo.toml --all-targets
python3 -B scripts/release/test-prepare-v3.py
