#!/usr/bin/env bash
# Run the Linux desktop suite in fresh processes so GPUI dispatchers cannot
# accumulate across the entire suite.
# Use scripts/check.sh --client for the client binary's compile-only check.
set -euo pipefail

repo=$(realpath "$(dirname "${BASH_SOURCE[0]}")/..")
manifest="$repo/crates/fuzukue/Cargo.toml"
binary=$(cargo test --locked --quiet --manifest-path "$manifest" --features headless-shot \
    --bin fuzukue-client --no-run --message-format=json-render-diagnostics |
    jq -ers 'map(select(.reason == "compiler-artifact" and .profile.test and
        .target.name == "fuzukue-client" and .executable != null)) |
        if length == 1 then .[0].executable else error("Expected one desktop test binary") end')

# Cargo runs these tests from the crate root.
cd "$repo/crates/fuzukue"
listing=$("$binary" --list --format terse)
tests=()
while IFS= read -r line; do
    if [[ $line == *": test" ]]; then
        tests+=("${line%: test}")
    fi
done <<< "$listing"
if (( ${#tests[@]} == 0 )); then
    echo "No desktop tests discovered" >&2
    exit 1
fi

# Each headless app starts a worker pool sized to the host's available CPUs.
batch_size=16
status=0
for (( start=0; start<${#tests[@]}; start+=batch_size )); do
    "$binary" --quiet --exact "${tests[@]:start:batch_size}" || status=1
done
exit "$status"
