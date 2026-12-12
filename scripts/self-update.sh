#!/usr/bin/env bash
set -euo pipefail

script_dir=$(realpath -- "$(dirname -- "$0")")
case "$script_dir" in
    /workspace|/workspace/*)
        echo 'Self-update must run on the WSL host. A Toryo job cannot wait for another job in its own slot.' >&2
        exit 1
        ;;
esac
repo=$(git -C "$script_dir" rev-parse --show-toplevel)
enrolled="$repo/target/self-update"
config="$enrolled/dogfood.toml"
runs="$enrolled/runs"

print_run() {
    local run=$1 result exit_code elapsed
    printf 'Self-update run %s\n' "$run"
    awk '/^Toryo (linux-x64|windows-x64) job / && !seen[$0]++' "$runs/$run/build.log"
    if [[ -f $runs/$run/result ]]; then
        read -r exit_code elapsed < "$runs/$run/result"
        if [[ $exit_code == 0 ]]; then result=succeeded; else result=failed; fi
        printf 'Self-update %s (exit %s, %s seconds).\n' "$result" "$exit_code" "$elapsed"
        tail -n 16 "$runs/$run/build.log" |
            awk '!/^Toryo (linux-x64|windows-x64) job /'
    elif flock -n "$runs/$run/active.lock" true; then
        echo 'The self-update coordinator was interrupted before recording a result.'
    else
        echo 'The self-update coordinator is running.'
    fi
    printf 'Status: %s/scripts/self-update.sh --status %s\n' "$repo" "$run"
    printf 'Build log: %s/%s/build.log\n' "$runs" "$run"
}

if [[ ${1:-} == --status ]]; then
    if (( $# > 2 )); then exit 2; fi
    run=${2:-}
    if [[ -z $run && -f $runs/latest ]]; then run=$(<"$runs/latest"); fi
    if [[ ! $run =~ ^[a-f0-9]{40}\.[a-zA-Z0-9]{8}$ || ! -f $runs/$run/build.log ]]; then
        echo 'No matching self-update run has been recorded.' >&2
        exit 1
    fi
    print_run "$run"
    exit
fi

coordinator_matches() {
    local executable=$1
    [[ $("$executable" publication-policy 2>/dev/null) == "$policy" &&
       $("$executable" build-id 2>/dev/null) == "$revision" ]]
}

ensure_coordinator() {
    local revision=$1 policy=remote-main-paired-build-v1
    tool="$enrolled/bin/fuzukue-release.$revision"
    export PATH="$HOME/.cargo/bin:$PATH"
    mkdir -p "$enrolled/tmp" || return
    export TMPDIR="$enrolled/tmp" TMP="$enrolled/tmp" TEMP="$enrolled/tmp" CARGO_BUILD_JOBS=2
    ulimit -n "$(ulimit -Hn)" || return
    if coordinator_matches "$tool"; then return; fi
    (
        flock 7 || exit
        if coordinator_matches "$tool"; then exit; fi
        local target="$enrolled/coordinator-target" source remote
        remote=$(GIT_TERMINAL_PROMPT=0 git -C "$repo" ls-remote --exit-code origin refs/heads/main) || exit
        if [[ $remote != "$revision"$'\trefs/heads/main' ]]; then
            echo "Requested SHA $revision does not match origin main ($remote)." >&2
            exit 1
        fi
        if ! GIT_NO_REPLACE_OBJECTS=1 git -C "$repo" cat-file -e "$revision^{commit}"; then
            GIT_TERMINAL_PROMPT=0 git -C "$repo" fetch --no-tags --no-write-fetch-head \
                --no-recurse-submodules origin "$revision" || exit
        fi
        source=$(mktemp -d "$enrolled/tmp/coordinator.XXXXXXXX") || exit
        trap 'rm -rf -- "$source"' EXIT
        GIT_NO_REPLACE_OBJECTS=1 git -C "$repo" archive "$revision" | tar -x -C "$source" || exit
        FUZUKUE_CLIENT_BUILD_ID="$revision" cargo build --manifest-path "$source/Cargo.toml" --target-dir "$target" \
            --locked --offline --release -p toryo-core --features developer-release \
            --bin fuzukue-release || exit
        if ! coordinator_matches "$target/release/fuzukue-release"; then
            echo "Built coordinator has an unexpected policy or build ID for $revision." >&2
            exit 1
        fi
        install -D -m 700 "$target/release/fuzukue-release" "$source/fuzukue-release" || exit
        mkdir -p -- "$(dirname -- "$tool")" || exit
        mv -T -- "$source/fuzukue-release" "$tool"
    ) 7>"$enrolled/coordinator.lock"
}

run_build() {
    ensure_coordinator "$1" || return
    "$tool" build "$config" "$@"
}

if [[ ${1:-} == --coordinator ]]; then
    run=$2
    [[ $# == 2 && $run =~ ^[a-f0-9]{40}\.[a-zA-Z0-9]{8}$ && -e /proc/$$/fd/8 ]]
    started=$SECONDS
    exit_code=0
    printf 'Self-update run %s started at %s\n' "$run" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    run_build "${run%%.*}" || exit_code=$?
    printf 'Self-update run %s finished at %s\n' "$run" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf '%s %s\n' "$exit_code" "$((SECONDS - started))" > "$runs/$run/result.pending"
    mv -T -- "$runs/$run/result.pending" "$runs/$run/result"
    exit "$exit_code"
fi

wait_for_build=false
selection=()
while (( $# )); do
    case $1 in
        --wait)
            if $wait_for_build; then exit 2; fi
            wait_for_build=true
            shift
            ;;
        --require-commit)
            if (( $# < 2 || ${#selection[@]} )); then exit 2; fi
            selection=("$2")
            shift 2
            ;;
        *)
            echo 'Usage: scripts/self-update.sh --require-commit FULL_SHA [--wait] | --status [RUN]' >&2
            exit 2
            ;;
    esac
done
if [[ ! ${selection[0]:-} =~ ^[0-9a-f]{40}$ ]]; then
    echo 'Supply the full lowercase SHA of origin main with --require-commit.' >&2
    exit 2
fi
if [[ ! -f $config ]]; then
    echo 'Set up self-update with scripts/install-self-update-windows.ps1 first.' >&2
    exit 1
fi
ensure_coordinator "${selection[0]}"
# The enrollment remains authoritative for both hosts until the offline move.
if grep -Eiq '[/\\](fuzukue-self-update|fuzukue-selfupdate)([/\\"]|$)' "$config"; then
    echo 'Using legacy self-update state paths. See docs/self-update-reenrollment.md for the offline migration.' >&2
fi
commit=$("$tool" resolve "$config" "${selection[0]}")

umask 077
mkdir -p "$runs"
exec 9>"$runs/dispatch.lock"
flock 9
run=
if [[ -f $runs/latest ]]; then
    latest=$(<"$runs/latest")
    if [[ $latest =~ ^[a-f0-9]{40}\.[a-zA-Z0-9]{8}$ &&
          -f $runs/$latest/active.lock ]] && ! flock -n "$runs/$latest/active.lock" true; then
        if [[ ${latest%%.*} != "$commit" ]]; then
            print_run "$latest"
            echo 'A different release is still running.' >&2
            exit 1
        fi
        run=$latest
        echo 'The selected commit already has an active self-update run.'
    fi
fi
if [[ -z ${run:-} ]]; then
    directory=$(mktemp -d "$runs/$commit.XXXXXXXX")
    run=${directory##*/}
    exec 8>"$directory/active.lock"
    flock -n 8
    : > "$directory/build.log"
    printf '%s\n' "$run" > "$runs/latest.pending"
    mv -T -- "$runs/latest.pending" "$runs/latest"
    # Release work belongs to the two Toryos. This detached process only submits,
    # retrieves the two results, and publishes after both succeeded.
    setsid --fork /usr/bin/bash "$script_dir/self-update.sh" --coordinator "$run" \
        9>&- </dev/null >> "$directory/build.log" 2>&1
    exec 8>&-
fi
exec 9>&-

if $wait_for_build; then
    flock "$runs/$run/active.lock" true
    print_run "$run"
    if [[ ! -f $runs/$run/result ]]; then exit 1; fi
    read -r exit_code _ < "$runs/$run/result"
    exit "$exit_code"
fi

# Leave time for the desk to send its reply. Slow admission can be checked later.
for ((attempt=0; attempt<120; attempt++)); do
    if [[ -f $runs/$run/result ]] ||
       awk '/^Toryo (linux-x64|windows-x64) job / {seen[$2] = 1}
            END {exit !(seen["linux-x64"] && seen["windows-x64"])}' "$runs/$run/build.log"; then
        break
    fi
    if flock -n "$runs/$run/active.lock" true; then break; fi
    sleep 1
done
if (( attempt == 120 )); then
    echo 'Some Toryo receipts are still pending. Check this run again with --status.'
fi
print_run "$run"
if [[ -f $runs/$run/result ]]; then
    read -r exit_code _ < "$runs/$run/result"
    exit "$exit_code"
fi
