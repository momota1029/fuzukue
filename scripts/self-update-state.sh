# Shared by the WSL worker and the offline migration.
resolve_self_update_state() {
    local parent=${1:-"$HOME/.local/state"}
    if [[ ! -f $parent/fuzukue/.self-update-state && -f $parent/fuzukue-v2/.self-update-state ]]; then
        printf '%s\n' "$parent/fuzukue-v2"
    elif [[ ! -f $parent/fuzukue/.self-update-state && -d $parent/fuzukue-self-update ]]; then
        printf 'Using %s; run scripts/migrate-state-root.sh with Fuzukue closed.\n' "$parent/fuzukue-self-update" >&2
        printf '%s\n' "$parent/fuzukue-self-update"
    else
        printf '%s\n' "$parent/fuzukue"
    fi
}
