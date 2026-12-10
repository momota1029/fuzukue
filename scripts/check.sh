#!/usr/bin/env bash
# Linux/WSL checks. The macOS entry point shares the runner below.
set -euo pipefail

usage() {
    printf 'Usage: %s [--server] [--i18n] [--client] [--toryo]\n' "${0##*/}"
}

server=false i18n=false client=false toryo=false
if (( $# == 0 )); then
    server=true i18n=true client=true
fi
for option in "$@"; do
    case "$option" in
        --server) server=true ;;
        --i18n) i18n=true ;;
        --client) client=true ;;
        --toryo) toryo=true ;;
        --help|-h) usage; exit 0 ;;
        *) printf 'Unknown check option: %s\n' "$option" >&2; usage >&2; exit 2 ;;
    esac
done

run_check() {
    local step=$1 status
    shift
    printf 'Checking %s...\n' "$step"
    if "$@"; then
        printf 'Passed: %s\n' "$step"
    else
        status=$?
        printf 'Failed: %s (exit %s)\n' "$step" "$status" >&2
        exit "$status"
    fi
}

cd -- "${BASH_SOURCE[0]%/*}/.."
# Resolve a relative override once so the client uses the same target directory.
if [[ -n ${CARGO_TARGET_DIR:-} && $CARGO_TARGET_DIR != /* ]]; then
    export CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"
fi

server_tmp=/tmp
client_env=(env TMPDIR=/tmp RUST_FONTCONFIG_DLOPEN=1)
if [[ $(uname -s) == Darwin ]]; then
    server_tmp=${TMPDIR:-/tmp}
    client_env=(env)
fi

if $server; then
    TMPDIR="$server_tmp" run_check 'server tests' cargo test --offline --locked -p fuzukue-server
fi
if $i18n; then
    run_check 'i18n tests' cargo test --offline --locked -p fuzukue-i18n
fi
if $client; then
    (
        cd crates/fuzukue
        run_check 'client type-check' "${client_env[@]}" cargo check --offline --locked --features fuzukue-client --bin fuzukue-client
    )
fi
if $toryo; then
    TMPDIR="$server_tmp" run_check 'Toryo tests' cargo test --offline --locked -p toryo-core
fi
