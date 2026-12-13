#!/bin/sh
# launchd owns this process group. Keep the server as the job's main PID.
set -eu
umask 077
base=$1
bin=$(cd "$(dirname "$0")/../MacOS" && pwd -P)
cd "$base"
# Toryo creates a fresh endpoint and owner file each time it starts.
rm -f owner-key endpoint
"$bin/toryo-server" "$base/toryo" fuzukue-mac --agent-owner --owner-key-file "$base/owner-key" >endpoint &
worker=$!
trap 'kill "$worker" 2>/dev/null || :' EXIT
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
exec "$bin/fuzukue-server" serve --home "$base"
