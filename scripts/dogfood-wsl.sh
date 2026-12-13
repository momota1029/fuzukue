#!/usr/bin/env bash
set -euo pipefail

state=
repo="$HOME/fuzukue-dogfood"
update_feed=${FUZUKUE_UPDATE_FEED:-}
client_address=
channel=dogfood
local_workspace=false
while [[ ${1:-} == --* ]]; do
    case "$1" in
        --state) state=${2:?Missing state directory} ;;
        --workspace) repo=${2:?Missing workspace directory} ;;
        --local-workspace) local_workspace=true; shift; continue ;;
        --update-feed) update_feed=${2:?Missing update feed} ;;
        --client) client_address=${2:?Missing client address} ;;
        --channel) channel=${2:?Missing update channel} ;;
        --expect-sequence) export FUZUKUE_UPDATE_EXPECT_SEQUENCE="${2:?Missing update sequence}" ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
    shift 2
done
if [[ -z $state ]]; then
    source "$(dirname -- "${BASH_SOURCE[0]}")/self-update-state.sh"
    state=$(resolve_self_update_state)
fi
update_root="$state/update-install"
updater="$state/update-bootstrap/toryo"
local_feed="$state/update-feed"
if [[ -z $update_feed && -f $update_root/update-feed-source ]]; then
    update_feed=$(<"$update_root/update-feed-source")
fi
if [[ -z $update_feed && $channel == dogfood && -f $local_feed/channels/dogfood/manifest.json ]]; then
    update_feed=$local_feed
fi
update_feed=${update_feed:-"$local_feed"}
if [[ ${1:-} == resolve-feed ]]; then
    printf '%s\n' "$update_feed"
    exit 0
fi
bin=${FUZUKUE_UPDATE_TORYO_DIR:-"$state/bin"}
management="$state/toryo"
key="$state/owner-key"
socket="$state/socket"
test_file="$state/project-test.json"
target=dogfood
checkout=dogfood-work
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

call_toryo() {
    local result
    result=$("$bin/toryo" "$socket" "$key" "$1") || return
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
    if [[ -f $state/bootstrap-v2 && -f $state/github-v2.json ]]; then
        export FUZUKUE_V2_IDLE="$(dirname -- "$update_feed")/github-wsl.idle"
        /usr/bin/python3 -I "$state/update-bootstrap/github_v2.py" "$state" \
            </dev/null >"$state/github-check.log" 2>&1 9>&- &
    fi
    # Preserve the existing Toryo journal when migrating a previously enrolled checkout.
    local saved_management="$state/environment-management"
    if [[ -f $saved_management ]]; then
        IFS= read -r management <"$saved_management"
    else
        if [[ -f $state/workspace-repository ]]; then
            local repository_key
            repository_key=$(printf %s "$(<"$state/workspace-repository")" | sha256sum)
            local previous="$state/toryo-workspaces/${repository_key%% *}"
            if [[ -d $previous ]]; then management=$previous; fi
        fi
        printf '%s\n' "$management" >"$saved_management.new"
        mv -- "$saved_management.new" "$saved_management"
    fi
    rm -f -- "$state/ready.json" "$state/stop-worker" "$state/drain-worker" \
        "$state/start-client" "$state/client-ready" "$state/toryo.endpoint" "$socket" "$key"
    if [[ -f $state/bootstrap-v2 && ! -f $test_file ]]; then
        printf 'null\n' >"$test_file"
    elif [[ ! -f $test_file ]]; then
        jq -n '{argv:["cargo","test","--locked","--offline","-p","fuzukue-i18n","supported_tags_and_plural_rules"],timeout:300000}' >"$test_file"
    fi

    export TMPDIR="$state/tmp" TMP="$state/tmp" TEMP="$state/tmp"
    if [[ ! -f $state/bootstrap-v2 ]]; then
        TORYO_RUST_TOOLCHAIN=$(dirname "$(dirname "$(rustup which rustc)")")
        export TORYO_RUST_TOOLCHAIN
    fi
    unset CODEX_HOME OPENAI_API_KEY CODEX_API_KEY
    FUZUKUE_IDLE_SHUTDOWN_FILE="$state/drain-worker" \
        "$bin/toryo-server" "$management" fuzukue-dogfood \
        --agent-owner --owner-key-file "$key" >"$state/toryo.endpoint" 9>&- &
    worker=$!
    client=
    trap 'if [[ -n $client ]]; then kill -TERM "$client" 2>/dev/null || true; wait "$client" || true; fi;
          kill -TERM "$worker" 2>/dev/null || true; wait "$worker" || true;
          rm -f -- "$state/ready.json" "$socket" "$key" "$state/toryo.endpoint" "$state/stop-worker" \
              "$state/drain-worker" "$state/start-client" "$state/client-ready"' EXIT
    trap 'exit 0' TERM INT HUP

    for ((i=0; i<150; i++)); do
        kill -0 "$worker"
        if [[ -s $state/toryo.endpoint ]]; then break; fi
        sleep 0.1
    done
    read -r endpoint <"$state/toryo.endpoint"
    [[ -S $endpoint ]] || { echo 'Toryo did not publish a socket' >&2; return 1; }
    ln -s -- "$endpoint" "$socket"
    ln -sfn -- "$bin/toryo-server" "$state/environment-bridge"

    open_default_workspace() {
        if $local_workspace; then
            workspace=$(jq -nc --arg path "$repo" '{op:"open_directory",path:$path}' |
                call_toryo agent | jq -er '.id') || return 1
            printf '%s\n' "$workspace" > "$state/workspace-id.new" || return 1
            mv -- "$state/workspace-id.new" "$state/workspace-id"
            return
        fi
        check_checkout && git -C "$repo" -c core.hooksPath=/dev/null merge --ff-only "$target" || return 1
        if [[ -f $state/workspace-id ]]; then
            read -r workspace <"$state/workspace-id" || return 1
        else
            registered=$(jq -nc --argjson root "$(printf %s "$repo" | od -An -tu1 -v |
                jq -Rs '[splits("\\s+") | select(length > 0) | tonumber]')" \
                '{op:"register_workspace",request:"dogfood-register",root:$root,settings:{slots:1,allowed_ignored_inputs:[],allow_local_connections:true}}' |
                call_toryo owner) || return 1
            workspace=$(jq -er '.accepted.id' <<<"$registered") || return 1
            printf '%s\n' "$workspace" >"$state/workspace-id.new" || return 1
            mv -- "$state/workspace-id.new" "$state/workspace-id" || return 1
        fi
        jq -nc --arg workspace "$workspace" '{op:"workspace_execution",workspace:$workspace,mode:"Writable"}' |
            call_toryo owner | jq -e '.approval_required == false and .policy.unavailable == null' >/dev/null ||
            { echo 'Dogfood requires a working Bubblewrap runner' >&2; return 1; }
        workspace_state=$(jq -nc --arg workspace "$workspace" '{op:"get_workspace",workspace:$workspace}' |
            call_toryo owner | jq -er '.state') || return 1
        if [[ $workspace_state != Open ]]; then
            jq -nc --arg workspace "$workspace" --arg request "dogfood-open-$run_id" \
                '{op:"open_workspace",workspace:$workspace,request:$request}' | call_toryo owner >/dev/null || return 1
        fi
    }

    if ! open_default_workspace; then
        echo 'The default WSL project is unavailable. Toryo can still open paths on this host.' >&2
        workspace=
    fi
    if [[ -n $workspace && ! -f $state/bootstrap-v2 ]]; then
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
    fi
    jq -n --arg run "$run_id" --arg workspace "$workspace" --arg bridge "$bin/toryo-server" \
        --slurpfile test "$test_file" '{run:$run,workspace:$workspace,bridge:$bridge,test:(if $workspace != "" then $test[0] else null end)}' >"$state/ready.json.new"
    mv -- "$state/ready.json.new" "$state/ready.json"
    while [[ ! -e $state/stop-worker ]]; do
        if [[ -n $client_address && -z $client && -f $state/start-client ]]; then
            FUZUKUE_MANAGED_CLIENT=1 FUZUKUE_CLIENT_UPDATE_READY="$state/client-ready" \
                "${FUZUKUE_UPDATE_CLIENT_DIR:?A WSL client requires a managed installation}/fuzukue-client" \
                "$client_address" 9>&- &
            client=$!
        fi
        if ! kill -0 "$worker" 2>/dev/null; then
            wait "$worker"
            [[ -e $state/drain-worker ]]
            return
        fi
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
    start)
        if [[ -f $update_root/state.json && -z ${FUZUKUE_UPDATE_INSTALL:-} ]]; then
            launch_options=(--state "$state" --workspace "$repo")
            if $local_workspace; then launch_options+=(--local-workspace); fi
            exec "$updater" update run "$update_root" bash "$0" "${launch_options[@]}" "$@"
        fi
        start_worker "${2:?Missing launch ID}" ;;
    stop) if [[ -d $state ]]; then touch "$state/stop-worker"; fi ;;
    drain) touch "$state/drain-worker" ;;
    promote) promote "${2:?Missing Toryo job ID}" ;;
    update)
        if [[ $# -gt 1 ]]; then
            exec "$updater" update apply "$update_root" "$update_feed" "$channel" toryo "$2"
        fi
        exec "$updater" update apply "$update_root" "$update_feed" "$channel" ;;
    status)
        exec "$updater" update status "$update_root" ;;
    protocol)
        exec "$updater" update protocol "$update_root" toryo ;;
    idle)
        exec "$updater" update idle "$update_root" ;;
    revert)
        exec "$updater" update revert "$update_root" toryo "${2:?Missing Windows server protocol window}" ;;
    *) echo 'Usage: dogfood-wsl.sh start LAUNCH_ID | stop | drain | promote JOB_ID | update | protocol | idle | revert PEER' >&2; exit 2 ;;
esac
