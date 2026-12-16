#!/bin/sh
set -eu
# Only the acknowledged running Dev release may supply the local research CLI.
base=${0%/*}
[ -d "$base" ] && [ ! -L "$base" ] || exit 1
manifest="$base/versions.json"
[ -f "$manifest" ] && [ ! -L "$manifest" ] || exit 1
# Take the ID, CLI type and hash from the same active release.
snapshot=$(/bin/cat "$manifest")
field() {
    printf '%s' "$snapshot" | /usr/bin/plutil -extract "current.$1" raw -o - -
}
id=$(field id)
case "$id" in ''|*[!0-9a-f]*) exit 1;; esac
[ "${#id}" = 32 ] || exit 1
case "$(field method_cli 2>/dev/null || true)" in
    fuzukue-server)
        if field hashes.secretaire >/dev/null 2>&1; then exit 1; fi
        tool=fuzukue-server ;;
    true|'') tool=secretaire ;;
    *) exit 1 ;;
esac
bin="$base/$id/$tool"
[ ! -L "$base/$id" ] && [ -f "$bin" ] && [ ! -L "$bin" ] && [ -x "$bin" ] || exit 1
expected=$(field "hashes.$tool")
actual=$(/usr/bin/openssl dgst -sha256 <"$bin")
[ "${actual##* }" = "$expected" ] || { echo 'Dev binary hash mismatch' >&2; exit 1; }
exec "$bin" research-harness "$@"
