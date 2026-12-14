#!/usr/bin/env bash
# Run on Linux from a checkout of the citations branch. The shared editor
# fixture has no writing routes. Attach the tests to a throwaway snapshot so
# the ordinary fixtures and the checkout are never changed.
set -euo pipefail
export CITATION_TESTS
CITATION_TESTS=$(cd "$(dirname "$0")" && pwd)
root=$(git -C "$CITATION_TESTS" rev-parse --show-toplevel)
out=$(realpath -m "${1:?Usage: run.sh OUTPUT_DIRECTORY}")
target=$(cd "$root" && bash scripts/worker-cargo.sh --target-path)
export CARGO_TARGET_DIR="$target" FUZUKUE_WORKER_TARGET_DIR="$target"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
git -C "$root" archive HEAD | tar -x -C "$stage"
cd "$stage"
git apply "$CITATION_TESTS/fixtures.diff"
cargo build --locked -p toryo-core --bin toryo-server
FUZUKUE_EDIT_TEST_BRIDGE="$target/debug/toryo-server" \
    cargo test --locked -p fuzukue-server --features dev-relay --lib \
    dev_relay_citations_round_trip -- --ignored
FUZUKUE_SHOT_CITATIONS=1 bash scripts/shot.sh --fuzukue-client-editor "$out"
for name in picker inserted diagnostics sudare; do
    test -s "$out/citation-$name.png"
done
