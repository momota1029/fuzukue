#!/bin/sh
# The distribution wrapper waits for both idle drains before exiting.
set -eu
umask 077
base=$1
bin=$(cd "$(dirname "$0")/../MacOS" && pwd -P)
cd "$base"
# Toryo creates a fresh endpoint and owner file each time it starts.
rm -f owner-key endpoint
distribution=false
if [ -f github-v2.json ] && [ -f github-python ]; then
    distribution=true
    rm -f github-service github-stopped github-drain github-worker-drain github-server.idle github-toryo.idle
    export FUZUKUE_IDLE_SHUTDOWN_FILE="$base/github-worker-drain"
    export FUZUKUE_V2_IDLE="$base/github-toryo.idle"
fi
"$bin/toryo-server" "$base/toryo" fuzukue-mac --agent-owner --owner-key-file "$base/owner-key" >endpoint &
worker=$!
cleanup_worker() {
    if "$distribution"; then
        touch github-worker-drain
        wait "$worker" || :
        if [ -f github-trial.json ]; then exit 0; fi
    else
        kill "$worker" 2>/dev/null || :
    fi
}
trap cleanup_worker EXIT
tries=0
until [ -s endpoint ]; do
    kill -0 "$worker"
    [ "$tries" -lt 60 ] || exit 1
    sleep 1
    tries=$((tries + 1))
done
IFS= read -r socket <endpoint
[ -S "$socket" ]
project="$HOME/fuzukue-v2-project"
[ -d "$project" ] && [ ! -L "$project" ] || exit 1
request=$(osascript -l JavaScript - "$project" <<'JXA'
function run(args) { return JSON.stringify({op: "open_directory", path: args[0]}); }
JXA
)
printf '%s\n' "$request" | "$bin/toryo" "$socket" owner-key agent >workspace.json
workspace=$(plutil -extract value.id raw -o - workspace.json)
[ -n "$workspace" ]
# Quote path and workspace as TOML basic strings, including spaces and quotes.
export FUZUKUE_ENVIRONMENT_ROUTES="$base/routes.toml"
osascript -l JavaScript - "$socket" "$workspace" >"$FUZUKUE_ENVIRONMENT_ROUTES" <<'JXA'
function run(args) {
    return '[[toryo]]\nhost = "mac"\nowner_key_file = "owner-key"\n' +
        'project_workspace = ' + JSON.stringify(args[1]) + '\n' +
        'connection = { kind = "this_pc", endpoint = ' + JSON.stringify(args[0]) + ' }';
}
JXA
cat project-model.toml >>"$FUZUKUE_ENVIRONMENT_ROUTES"
if "$distribution"; then
    (
        while [ -e "$base/install.lock" ]; do sleep 2; done
        IFS= read -r python < "$base/github-python"
        exec "$python" -I "$bin/../Resources/github_v2.py" "$base"
    ) </dev/null >"$base/github-check.log" 2>&1 &
    FUZUKUE_V2_IDLE="$base/github-server.idle" FUZUKUE_IDLE_SHUTDOWN_FILE="$base/github-drain" \
        "$bin/fuzukue-server" serve --home "$base" &
    server=$!
    printf '%s %s %s\n' "$server" "$worker" "$$" > github-service.new
    mv github-service.new github-service
    trap - EXIT
    result=0
    wait "$server" || result=$?
    touch github-worker-drain
    wait "$worker" || result=$?
    rm -f github-service
    if [ "$result" -eq 0 ] && [ -e github-drain ]; then touch github-stopped; fi
    if [ -f github-trial.json ]; then exit 0; fi
    exit "$result"
fi
exec "$bin/fuzukue-server" serve --home "$base"
