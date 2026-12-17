#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../../../../../../.." && pwd)
out=$(realpath -m "${1:?Usage: run.sh OUTPUT_DIRECTORY}")
target=$(cd "$root" && bash scripts/worker-cargo.sh --target-path)
export CARGO_TARGET_DIR="$target" FUZUKUE_WORKER_TARGET_DIR="$target"
cd "$root"
cargo test --locked -p toryo-core --lib documents::citations
cargo test --locked -p fuzukue-server-protocol --test writing
cargo build --locked -p toryo-core --bin toryo-server
FUZUKUE_EDIT_TEST_BRIDGE="$target/debug/toryo-server" \
    cargo test --locked -p fuzukue-server --features dev-relay --lib \
    dev_relay_citations_round_trip -- --ignored
FUZUKUE_SHOT_CITATIONS=1 bash scripts/shot.sh --fuzukue-client-editor "$out"
for name in picker inserted diagnostics sudare counts locations literature review review-claim review-teaching review-run review-jump review-related jump; do
    test -s "$out/citation-$name.png"
done
