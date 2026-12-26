#!/bin/bash
# Run after the fixture is built. Individual launch failures are observations.
set -euo pipefail
root=$1
source_dir=$2
profile="$root/staged.sb"
stdout="$root/staged.stdout"
stderr="$root/staged.stderr"
shell_stderr="$root/staged-shell.stderr"

run_stage() {
    local name=$1 expected_marker=$2 status marker
    shift 2
    printf '\n=== stage %s ===\ncommand:' "$name"
    printf ' %q' "$@"
    printf '\n'
    # Capture a shell signal report in the stage that produced it.
    if { "$@" >"$stdout" 2>"$stderr"; } 2>"$shell_stderr"; then status=0; else status=$?; fi
    printf 'exit_status: %d\nstdout:\n' "$status"
    /bin/cat "$stdout"
    printf '\nstderr:\n'
    /bin/cat "$stderr"
    printf '\nshell_stderr:\n'
    /bin/cat "$shell_stderr"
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
codex_base="$source_dir/codex-seatbelt-base.sbpl"
codex_policy=$(/bin/cat "$codex_base")$'\n''(allow file-read*)'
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
candidate_profile="$source_dir/macos.sb"
candidate_params=(-D "ROOT=$root" -D OMIT=none)
run_stage 12-original-candidate yes "${sandbox[@]}" "${candidate_params[@]}" -f "$candidate_profile" "$root/probe" launch

# Change profile delivery and the separator one at a time.
codex_profile="$root/codex-full-read.sb"
printf '%s\n' "$codex_policy" >"$codex_profile"
run_stage 13-codex-file-with-separator yes "${sandbox[@]}" -f "$codex_profile" -- "$root/probe" launch
run_stage 14-codex-file-without-separator yes "${sandbox[@]}" -f "$codex_profile" "$root/probe" launch
run_stage 15-candidate-with-separator yes "${sandbox[@]}" "${candidate_params[@]}" -f "$candidate_profile" -- "$root/probe" launch

# Copy only the pinned sysctl-read block, retaining its names and prefixes.
codex_sysctl_read=$(/usr/bin/awk '
    /^\(allow sysctl-read$/ { copying = 1; blocks++ }
    copying { print }
    copying && /^\)$/ { copying = 0 }
    END { if (blocks != 1 || copying) exit 1 }
' "$codex_base")

candidate_variant() {
    local name=$1
    shift
    {
        /bin/cat "$candidate_profile"
        printf '\n'
        printf '%s\n' "$@"
    } >"$profile"
    printf '\nprofile for %s:\n' "$name"
    /bin/cat "$profile"
    run_stage "$name" yes "${sandbox[@]}" "${candidate_params[@]}" -f "$profile" -- "$root/probe" launch
}
candidate_variant 16-candidate-read-metadata '(allow file-read-metadata)'
candidate_variant 17-candidate-full-read '(allow file-read*)'
candidate_variant 18-candidate-codex-sysctl-read "$codex_sysctl_read"
candidate_variant 19-candidate-full-read-and-codex-sysctl '(allow file-read*)' "$codex_sysctl_read"

# First establish that the added parameter alone leaves the baseline working.
run_stage 20-codex-full-read-with-fixture-param yes "${sandbox[@]}" -D "FIXTURE=$root/probe" -f "$codex_profile" -- "$root/probe" launch
codex_literal_exec="$root/codex-full-read-literal-exec.sb"
/usr/bin/awk '
    /^\(allow process-exec\)$/ { $0 = "(allow process-exec (literal (param \"FIXTURE\")))"; replaced++ }
    { print }
    END { if (replaced != 1) exit 1 }
' "$codex_profile" >"$codex_literal_exec"
run_stage 21-codex-full-read-literal-exec yes "${sandbox[@]}" -D "FIXTURE=$root/probe" -f "$codex_literal_exec" -- "$root/probe" launch
run_stage 22-codex-base-without-full-read yes "${sandbox[@]}" -f "$codex_base" -- "$root/probe" launch
