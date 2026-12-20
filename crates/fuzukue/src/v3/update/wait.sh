set -eu
trap 'rm -f -- "$FUZUKUE_VERIFIED_ARCHIVE"; rmdir "$(dirname "$FUZUKUE_VERIFIED_ARCHIVE")"' EXIT
for process in "$FUZUKUE_GUI_PID" "$FUZUKUE_WAIT_PID"; do
    for ((i=0; i<120; i++)); do
        kill -0 "$process" 2>/dev/null || break
        sleep 0.25
    done
    if kill -0 "$process" 2>/dev/null; then exit 1; fi
done
[[ ! -e $FUZUKUE_UPDATE_OFF ]] || exit 0
if [[ $OSTYPE == linux* ]]; then
    [[ $(readlink -f "$HOME/.local/bin/fuzukue") == "${FUZUKUE_CURRENT%/linux/*}/scripts/start-v3-linux.sh" ]] || exit 1
    actual=$(sha256sum <"$FUZUKUE_CURRENT")
else
    actual=$(shasum -a 256 <"$FUZUKUE_CURRENT")
fi
[[ ${actual%% *} == "$FUZUKUE_INCUMBENT" ]] || exit 1
