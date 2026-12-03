#!/bin/bash
# Run after the fixture is built. Individual launch failures are observations.
set -euo pipefail
root=$1
source_dir=$2
profile="$root/staged.sb"
stdout="$root/staged.stdout"
stderr="$root/staged.stderr"

run_stage() {
    local name=$1 expected_marker=$2 status marker
    shift 2
    printf '\n=== stage %s ===\ncommand:' "$name"
    printf ' %q' "$@"
    printf '\n'
    # A signal or nonzero exit must not prevent later stages from running.
    if "$@" >"$stdout" 2>"$stderr"; then status=0; else status=$?; fi
    printf 'exit_status: %d\nstdout:\n' "$status"
    /bin/cat "$stdout"
    printf '\nstderr:\n'
    /bin/cat "$stderr"
    if [[ $expected_marker == no ]]; then
        marker=not-applicable
    elif /usr/bin/grep -Fxq 'Entered native fixture' "$stdout"; then
        marker=present
    else
        marker=absent
    fi
    printf '\nfixture_entry_marker: %s\n' "$marker"
}

sandbox=(/usr/bin/env -i PATH=/usr/bin:/bin TORYO_PROBE_ALLOWED=visible /usr/bin/sandbox-exec)
run_stage 00-seatbelt-allow-default no "${sandbox[@]}" -p '(version 1)(allow default)' /usr/bin/true
run_stage 01-fixture-allow-default yes "${sandbox[@]}" -p '(version 1)(allow default)' "$root/probe" launch

# Pinned Codex base plus its full-disk-read policy. This deliberately broad
# comparison tests startup only; it is not the Toryo confinement candidate.
codex_policy=$(/bin/cat "$source_dir/codex-seatbelt-base.sbpl")$'\n''(allow file-read*)'
run_stage 01b-codex-base-full-read yes "${sandbox[@]}" -p "$codex_policy" -- "$root/probe" launch

# Each profile is the preceding profile plus exactly one candidate rule group.
printf '%s\n' '(version 1)' '(deny default)' \
    '(define root (param "ROOT"))' \
    '(define fixture (string-append root "/probe"))' \
    '(define scratch (string-append root "/scratch"))' >"$profile"
stage_profile() {
    printf '\nprofile for %s:\n' "$1"
    /bin/cat "$profile"
    run_stage "$1" yes "${sandbox[@]}" -D "ROOT=$root" -f "$profile" "$root/probe" launch
}
stage_profile 02-deny-default
printf '%s\n' '(allow process-exec (literal fixture))' >>"$profile"
stage_profile 03-process-exec
printf '%s\n' '(allow file-read* (literal fixture))' >>"$profile"
stage_profile 04-fixture-read
printf '%s\n' '(allow file-map-executable (literal fixture))' >>"$profile"
stage_profile 05-fixture-map
printf '%s\n' '(allow file-read* (subpath "/usr/lib") (subpath "/System/Library/dyld") (subpath "/private/var/db/dyld") (subpath "/System/Cryptexes/OS/System/Library/dyld") (subpath "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld"))' >>"$profile"
stage_profile 06-dyld-read
printf '%s\n' '(allow file-map-executable (subpath "/usr/lib") (subpath "/System/Library/dyld") (subpath "/private/var/db/dyld") (subpath "/System/Cryptexes/OS/System/Library/dyld") (subpath "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld"))' >>"$profile"
stage_profile 07-dyld-map
printf '%s\n' '(allow sysctl-read (sysctl-name "hw.machine" "hw.memsize" "hw.ncpu" "hw.pagesize" "kern.osrelease" "kern.osversion" "kern.usrstack64" "sysctl.proc_cputype") (sysctl-name-prefix "hw.optional."))' >>"$profile"
stage_profile 08-loader-sysctl
printf '%s\n' '(allow process-fork)' >>"$profile"
stage_profile 09-process-fork
printf '%s\n' '(allow file-read* (literal (string-append root "/input")) (subpath scratch))' >>"$profile"
stage_profile 10-input-scratch-read
printf '%s\n' '(allow file-write* (subpath scratch))' >>"$profile"
stage_profile 11-scratch-write
run_stage 12-original-candidate yes "${sandbox[@]}" -D "ROOT=$root" -D OMIT=none -f "$source_dir/macos.sb" "$root/probe" launch
