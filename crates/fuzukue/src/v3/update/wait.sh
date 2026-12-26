set -eu
trap 'rm -f -- "$FUZUKUE_VERIFIED_ARCHIVE"; rmdir "$(dirname "$FUZUKUE_VERIFIED_ARCHIVE")"' EXIT
# Only positive, individual PIDs. All windows share one shutdown deadline.
watched="$FUZUKUE_GUI_PID $FUZUKUE_WAIT_PID${FUZUKUE_OTHER_PIDS:+ $FUZUKUE_OTHER_PIDS}"
pid_list='^[1-9][0-9]{0,9}( [1-9][0-9]{0,9})+$'
[[ $watched =~ $pid_list ]] || exit 1
IFS=' ' read -r -a pids <<< "$watched"
deadline=$((SECONDS + 30))
for process in "${pids[@]}"; do
    (( process <= 2147483647 )) || exit 1
    while kill -0 "$process" 2>/dev/null; do
        if (( SECONDS >= deadline )); then
            echo "Fuzukue is still running (PID $process)." >&2
            exit 1
        fi
        sleep 0.25
    done
done
[[ ! -e $FUZUKUE_UPDATE_OFF ]] || exit 0
if [[ $OSTYPE == linux* ]]; then
    [[ $(readlink -f "$HOME/.local/bin/fuzukue") == "${FUZUKUE_CURRENT%/linux/*}/scripts/start-v3-linux.sh" ]] || exit 1
    actual=$(sha256sum <"$FUZUKUE_CURRENT")
else
    actual=$(shasum -a 256 <"$FUZUKUE_CURRENT")
fi
[[ ${actual%% *} == "$FUZUKUE_INCUMBENT" ]] || exit 1
