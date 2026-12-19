#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
target=$(bash scripts/worker-cargo.sh --target-path)
export V3SERVER=${V3SERVER:-"$target/debug/fuzukue-v3-server"}
export V3CLIENT=${V3CLIENT:-"$target/debug/fuzukue-v3-client"}
export YULANG_DIR=${YULANG_DIR:-"$HOME/yulang"}
: "${FUZUKUE_YUMARK_CANVAS:?path to yumark_canvas}" "${FUZUKUE_YUMARK_APP:?path to yumark-app}" "${YUMARK_FONTS:?font directory}"
if [[ ${V3_SKIP_BUILD:-0} != 1 ]]; then
    bash scripts/worker-cargo.sh build --locked -p fuzukue-v3-server
    bash scripts/worker-cargo.sh build --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-v3-client
fi
exec xvfb-run -a -s '-screen 0 1360x866x24' env -u WAYLAND_DISPLAY python3 -B scripts/shot-v3.py "${1:-$target/v3-shots}"
