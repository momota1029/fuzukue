#!/usr/bin/env bash
set -euo pipefail

state="$HOME/.local/state/fuzukue-dogfood"
repo="$HOME/fuzukue-dogfood"
while [[ ${1:-} == --* ]]; do
    case "$1" in
        --state) state=${2:?Missing state directory} ;;
        --workspace) repo=${2:?Missing workspace directory} ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
    shift 2
done
management="$state/toryo"
key="$state/owner-key"
socket="$state/socket"
test_file="$state/project-test.json"
target=dogfood
checkout=dogfood-work
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

call_toryo() {
    local result
    result=$("$state/bin/toryo" "$socket" "$key" "$1") || return
    if jq -e '.type == "error"' >/dev/null <<<"$result"; then
        jq -c '.value' >&2 <<<"$result"
        return 1
    fi
    jq -ec '.value' <<<"$result"
}

check_checkout() {
    if [[ $(git -C "$repo" symbolic-ref --short HEAD) != "$checkout" ||
          -n $(git -C "$repo" status --porcelain) ]]; then
        echo "Expected a clean $checkout worktree at $repo" >&2
        return 1
    fi
}

start_worker() {
    local run_id=$1 endpoint registered workspace workspace_state kind source
    mkdir -p "$state/tmp"
    exec 9>"$state/worker.lock"
    flock -n 9 || { echo 'Dogfood Toryo is already starting or running' >&2; return 1; }
    check_checkout
    git -C "$repo" -c core.hooksPath=/dev/null merge --ff-only "$target"
    rm -f -- "$state/ready.json" "$state/stop-worker" "$socket" "$key"
    if [[ ! -f $test_file ]]; then
        jq -n '{argv:["cargo","test","--locked","--offline","-p","fuzukue-i18n","supported_tags_and_plural_rules"],timeout:300000}' >"$test_file"
    fi

    export TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp"
    TORYO_RUST_TOOLCHAIN=$(dirname "$(dirname "$(rustup which rustc)")")
    export TORYO_RUST_TOOLCHAIN
    unset CODEX_HOME OPENAI_API_KEY CODEX_API_KEY
    "$state/bin/toryo-server" "$management" fuzukue-dogfood \
        --agent-owner --owner-key-file "$key" >"$state/toryo.endpoint" 9>&- &
    worker=$!
    trap 'kill -TERM "$worker" 2>/dev/null || true; wait "$worker" || true;
          rm -f -- "$state/ready.json" "$socket" "$key" "$state/toryo.endpoint" "$state/stop-worker"' EXIT
    trap 'exit 0' TERM INT HUP

    for ((i=0; i<150; i++)); do
        kill -0 "$worker"
        if [[ -s $state/toryo.endpoint ]]; then break; fi
        sleep 0.1
    done
    read -r endpoint <"$state/toryo.endpoint"
    [[ -S $endpoint ]] || { echo 'Toryo did not publish a socket' >&2; return 1; }
    ln -s -- "$endpoint" "$socket"

    if [[ -f $state/workspace-id ]]; then
        read -r workspace <"$state/workspace-id"
    else
        registered=$(jq -nc --argjson root "$(printf %s "$repo" | od -An -tu1 -v |
            jq -Rs '[splits("\\s+") | select(length > 0) | tonumber]')" \
            '{op:"register_workspace",request:"dogfood-register",root:$root,settings:{slots:1,allowed_ignored_inputs:[]}}' |
            call_toryo owner)
        workspace=$(jq -er '.accepted.id' <<<"$registered")
        printf '%s\n' "$workspace" >"$state/workspace-id.new"
        mv -- "$state/workspace-id.new" "$state/workspace-id"
    fi
    jq -nc --arg workspace "$workspace" '{op:"workspace_execution",workspace:$workspace,mode:"Writable"}' |
        call_toryo owner | jq -e '.approval_required == false and .policy.unavailable == null' >/dev/null ||
        { echo 'Dogfood requires a working Bubblewrap runner' >&2; return 1; }
    workspace_state=$(jq -nc --arg workspace "$workspace" '{op:"get_workspace",workspace:$workspace}' |
        call_toryo owner | jq -er '.state')
    if [[ $workspace_state != Open ]]; then
        jq -nc --arg workspace "$workspace" --arg request "dogfood-open-$run_id" \
            '{op:"open_workspace",workspace:$workspace,request:$request}' | call_toryo owner >/dev/null
    fi

    local repo_hash cargo_cache destination
    # Toryo keys shared builds by the bytes of the canonical repository path.
    repo_hash=$(realpath --zero -- "$repo" | tr -d '\000' | sha256sum)
    cargo_cache="$management/build-cache/repo-${repo_hash%% *}/cargo"
    # Seed the public crates.io cache and the Git source pinned in Cargo.lock.
    for kind in cache index; do
        mkdir -p "$cargo_cache/registry/$kind"
        for source in "$HOME/.cargo/registry/$kind"/index.crates.io-*; do
            if [[ -d $source ]]; then cp -au -- "$source" "$cargo_cache/registry/$kind/"; fi
        done
    done
    mkdir -p "$cargo_cache/git/db"
    for source in "$HOME/.cargo/git/db"/tojihimo-*; do
        [[ -d $source ]] || continue
        destination="$cargo_cache/git/db/${source##*/}"
        if [[ -d $destination ]]; then
            git -C "$destination" fetch --quiet "$source" '+refs/*:refs/*'
        else
            git clone --quiet --mirror --no-hardlinks "$source" "$destination"
        fi
    done
    jq -n --arg run "$run_id" --arg workspace "$workspace" --slurpfile test "$test_file" \
        '{run:$run,workspace:$workspace,test:$test[0]}' >"$state/ready.json.new"
    mv -- "$state/ready.json.new" "$state/ready.json"
    while [[ ! -e $state/stop-worker ]]; do
        kill -0 "$worker"
        sleep 0.5
    done
}

promote() {
    local job=$1 workspace item head integrated
    check_checkout
    git -C "$repo" merge-base --is-ancestor HEAD "$target"
    exec 8>"$state/promote.lock"
    flock -n 8 || { echo 'Dogfood promotion is already running' >&2; return 1; }
    workspace=$(jq -er '.workspace' "$state/ready.json")
    item=$(jq -nc --arg job "$job" --arg target "$target" --slurpfile test "$test_file" \
        '{op:"enqueue",job:$job,target:$target,test:$test[0]}' | call_toryo agent)
    if [[ $(jq -r '.[0].status' <<<"$item") != promoted ]]; then
        head=$(jq -nc --arg workspace "$workspace" --arg target "$target" \
            '{op:"queue",workspace:$workspace,target:$target}' | call_toryo agent |
            jq -r '[.[] | select(.status != "promoted" and .status != "returned")][0].job // ""')
        if [[ $head != "$job" ]]; then
            echo "The integration queue must process $head before $job" >&2
            return 1
        fi
        integrated=$(jq -nc --arg workspace "$workspace" --arg target "$target" \
            '{op:"integrate_next",workspace:$workspace,target:$target}' | call_toryo agent)
        jq -c '.[0] | {id,job,status,message,test:(.attempts[-1].test | {outcome,log_directory})}' <<<"$integrated"
        jq -e --arg job "$job" '.[0] | .job == $job and .status == "promoted"' >/dev/null <<<"$integrated" ||
            { echo 'The requested job was not promoted by Toryo' >&2; return 1; }
    fi
    git -C "$repo" -c core.hooksPath=/dev/null merge --ff-only "$target"
}

case "${1:-}" in
    start) start_worker "${2:?Missing launch ID}" ;;
    stop) if [[ -d $state ]]; then touch "$state/stop-worker"; fi ;;
    promote) promote "${2:?Missing Toryo job ID}" ;;
    *) echo 'Usage: dogfood-wsl.sh start LAUNCH_ID | stop | promote JOB_ID' >&2; exit 2 ;;
esac
