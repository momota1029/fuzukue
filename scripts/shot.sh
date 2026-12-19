#!/usr/bin/env bash
# Capture the Linux GPUI client on a private virtual display.
set -euo pipefail

if [[ ${1:-} == --fuzukue-v3 ]]; then
    shift
    exec bash "$(dirname "$0")/shot-v3.sh" "$@"
fi

usage() {
    echo "usage: scripts/shot.sh [--scenario | <project-dir>] <scenario.json> [out-dir]" >&2
    echo "       scripts/shot.sh --all [out-dir]" >&2
    echo "       scripts/shot.sh --check-deps" >&2
    echo "       scripts/shot.sh --fuzukue-client [out-dir]" >&2
    echo "       scripts/shot.sh --research-desk-{home,groups,book,plan,proof,explore} [out-dir]" >&2
    echo "       scripts/shot.sh --workspace-navigation [out-dir]" >&2
    echo "       scripts/shot.sh --take-a-break [out-dir]" >&2
    echo "       scripts/shot.sh --development-chat [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-latency [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-tabs [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-editor [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-folder-actions [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-rename [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-restart [out-dir]" >&2
    echo "       scripts/shot.sh --fuzukue-client-attachments ADDRESS [out-dir]" >&2
    echo "       scripts/shot.sh --rich-document [out-dir]" >&2
    echo "       scripts/shot.sh --rich-document-reader [out-dir]" >&2
    echo "       scripts/shot.sh --rich-document-reader-corpus <document-dir> [out-dir]" >&2
    exit 2
}

[[ $# -ge 1 ]] || usage
root=$(cd "$(dirname "$0")/.." && pwd)
check_deps=false
attachment_address=
latency_fixture=false
tabs_fixture=false
editor_fixture=false
rename_fixture=false
restart_fixture=false
desk_path=
reader_corpus=
mode=fuzukue-client
scenario_args=()
stem=${1#--}
case $1 in
    --all)
        [[ $# -le 2 ]] || usage
        scenario_args=("" "$@")
        ;;
    --check-deps) [[ $# == 1 ]] || usage; check_deps=true ;;
    --fuzukue-client) ;;
    --take-a-break)
        stem=fuzukue-client
        export FUZUKUE_SHOT_RESEARCH=parallel FUZUKUE_SHOT_BREAK=1
        export FUZUKUE_HARNESS_LANG=${FUZUKUE_HARNESS_LANG:-en}
        ;;
    --development-chat)
        stem=fuzukue-client
        export FUZUKUE_HARNESS_LANG=${FUZUKUE_HARNESS_LANG:-en}
        export FUZUKUE_SHOT_DEVELOPMENT="$FUZUKUE_HARNESS_LANG"
        ;;
    --research-desk-groups|--workspace-navigation)
        stem=fuzukue-client
        if [[ $1 == --workspace-navigation ]]; then export FUZUKUE_SHOT_NAVIGATION=1; fi
        export FUZUKUE_SHOT_RESEARCH=parallel FUZUKUE_SHOT_GROUPS=day
        export FUZUKUE_HARNESS_LANG=${FUZUKUE_HARNESS_LANG:-en}
        ;;
    --research-desk-home|--research-desk-book|--research-desk-plan|--research-desk-proof|--research-desk-explore)
        desk_path=${1#--research-desk-}
        if [[ $desk_path == plan ]]; then
            desk_path=book
            export FUZUKUE_SHOT_PLAN=1
        fi
        stem=fuzukue-client
        ;;
    --fuzukue-client-attachments)
        [[ $# -ge 2 ]] || usage
        attachment_address=$2
        shift
        ;;
    --fuzukue-client-rename|--fuzukue-client-folder-actions)
        if [[ $1 == --fuzukue-client-folder-actions ]]; then export FUZUKUE_SHOT_FOLDER_ACTIONS=1; fi
        rename_fixture=true
        ;;
    --fuzukue-client-restart) restart_fixture=true ;;
    --fuzukue-client-editor) editor_fixture=true ;;
    --fuzukue-client-latency) latency_fixture=true ;;
    --fuzukue-client-tabs) tabs_fixture=true ;;
    --rich-document-reader-corpus)
        [[ $# -ge 2 ]] || usage
        reader_corpus=$(realpath -e -- "$2")
        [[ -d $reader_corpus ]] || usage
        mode=rich-document
        stem=rich-document-reader
        shift
        ;;
    --rich-document-reader) mode=rich-document; reader_fixture=true ;;
    --rich-document) mode=rich-document ;;
    *)
        # Older callers pass a project before the JSON. Only use it to
        # protect the checkout from writes. Each suite owns its inputs.
        project=
        if [[ $1 == --scenario ]]; then
            shift
        elif [[ -d $1 ]]; then
            project=$(realpath -e -- "$1")
            shift
        fi
        [[ $# -ge 1 && $# -le 2 && -f $1 ]] || usage
        scenario_args=("$project" "$@")
        ;;
esac
shift
[[ $# -le 1 ]] || usage
if [[ ${FUZUKUE_SHOT_TORYO_WORKSPACE:-} == 1 ]]; then
    if [[ $editor_fixture == true ]]; then
        if [[ -z ${FUZUKUE_SHOT_YUMARK_APP:-} && -z ${FUZUKUE_SHOT_YUMARK_ARTICLE:-} ]]; then
            echo "The single-workspace editor capture requires FUZUKUE_SHOT_YUMARK_ARTICLE or FUZUKUE_SHOT_YUMARK_APP. The general editor fixture injects synthetic save failures." >&2
            exit 2
        fi
    elif [[ $rename_fixture == true && ${FUZUKUE_SHOT_FOLDER_ACTIONS:-} == 1 ]]; then
        if [[ ${FUZUKUE_SHOT_WORKSPACE_ENTRY:-} == 1 || ( ${FUZUKUE_SHOT_MCP:-} == 1 && -z ${FUZUKUE_SHOT_YUMARK_APP:-} ) ]]; then
            echo "The workspace entry and general desktop MCP fixtures require multiple environments. Use the folder capture or the Yumark app MCP fixture." >&2
            exit 2
        fi
    else
        echo "FUZUKUE_SHOT_TORYO_WORKSPACE=1 supports --fuzukue-client-editor and --fuzukue-client-folder-actions." >&2
        exit 2
    fi
fi
if [[ -n ${FUZUKUE_SHOT_YUMARK_APP:-} && ( $editor_fixture == true || ( $rename_fixture == true && ${FUZUKUE_SHOT_MCP:-} == 1 ) ) ]]; then
    FUZUKUE_SHOT_YUMARK_APP=$(realpath -e -- "$FUZUKUE_SHOT_YUMARK_APP")
    [[ -f $FUZUKUE_SHOT_YUMARK_APP ]] || { echo "Expected a Yumark app source file" >&2; exit 2; }
    [[ ${FUZUKUE_YUMARK_APP:-} == /* && -f $FUZUKUE_YUMARK_APP && -x $FUZUKUE_YUMARK_APP ]] || {
        echo "Set FUZUKUE_YUMARK_APP to the absolute path of the yumark-app executable" >&2
        exit 2
    }
fi
temp_root=$(realpath -m -- "${TMPDIR:-/tmp}")
out=$(realpath -m -- "${1:-$temp_root/lab-shots/${stem%.json}}")
source "$root/scripts/compat-env.sh"
fuzukue_legacy_env FUZUKUE_HARNESS_LANG FUZUKUE_SHOT_VK_DRIVER
[[ $(uname -s) == Linux ]] || { echo "shot.sh requires Linux." >&2; exit 2; }
command -v python3 >/dev/null || { echo "Missing dependency: python3" >&2; exit 2; }
# Check before creating files or building. Linux Xvfb uses an abstract Unix socket.
python3 - "$mode" <<'PYTHON'
import os
import socket
import sys

try:
    if sys.argv[1] == "fuzukue-client":
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(b"\0fuzukue-shot-" + os.urandom(8).hex().encode())
        listener.listen()
except PermissionError:
    print("headless capture needs loopback sockets; this environment forbids them", file=sys.stderr)
    sys.exit(77)
PYTHON
for program in cargo cc setsid xvfb-run Xvfb xauth xdpyinfo import identify; do
    command -v "$program" >/dev/null || { echo "Missing dependency: $program" >&2; exit 2; }
done

if (( ${#scenario_args[@]} )); then
    exec python3 "$root/scripts/shot-scenario.py" "${scenario_args[@]}"
fi
cd "$root"

# Use a separate temporary home and state. Discard local build caches and make
# sure symlinks in the copy cannot point to the original checkout.
run=$(mktemp -d "$temp_root/fuzukue-shot.XXXXXXXX")
if [[ -n ${TMPDIR:-} ]]; then
    export TMPDIR="$temp_root"
fi
server=
server_group=
pinned_client=
cleanup() {
    local result=$?
    if [[ -n $server ]]; then
        kill -TERM -- "$server_group" 2>/dev/null || kill "$server" 2>/dev/null || true
        for _ in {1..20}; do
            kill -0 "$server" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL -- "$server_group" 2>/dev/null || true
        wait "$server" 2>/dev/null || true
        if [[ $latency_fixture == true ]]; then
            grep -E "^(tab_transport|store_access|toryo_call) " "$run/server.log" >&2 || true
        fi
        if (( result != 0 )); then cat "$run/server.log" >&2; fi
        if [[ -s "$run/ui-actions.log" ]]; then
            cp "$run/ui-actions.log" "$out/ui-actions.log"
            if (( result != 0 )); then tail -n 32 "$run/ui-actions.log" >&2; fi
        fi
    fi
    if (( result != 0 )) && [[ -s $run/xvfb.log ]]; then tail -n 20 "$run/xvfb.log" >&2; fi
    if [[ -n $pinned_client ]]; then rm -f -- "$pinned_client"; fi
    rm -rf -- "$run"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$run"/{bin,cache,config,data,fonts,home,link,runtime,state,tmp}
if [[ ${FUZUKUE_SHOT_NAVIGATION:-} == 1 ]]; then
    export FUZUKUE_SHOT_NAVIGATION_CONTROL="$run"
fi
if [[ -n $desk_path ]]; then
    export FUZUKUE_SHOT_RESEARCH=1 FUZUKUE_SHOT_DESK_PATH="$desk_path"
    export FUZUKUE_SHOT_DESK_CONTROL="$run"
    export FUZUKUE_HARNESS_LANG=${FUZUKUE_HARNESS_LANG:-en}
fi
# The configured Toryo test discards /tmp at exit. Keep the synthetic client
# captures in the shared target so the worker can inspect the printed paths.
if [[ $restart_fixture == true && $# == 0 && ${CARGO_TARGET_DIR:-} == /build/target ]]; then
    out=$(mktemp -d "$CARGO_TARGET_DIR/restart-shots.XXXXXXXX")
    echo "Restart captures: $out" >&2
fi
if [[ $editor_fixture == true && $# == 0 && ${CARGO_TARGET_DIR:-} == /build/target ]]; then
    out=$(mktemp -d "$CARGO_TARGET_DIR/editor-shots.XXXXXXXX")
elif [[ $stem == fuzukue-client && $# == 0 && ${CARGO_TARGET_DIR:-} == /build/target && -z $attachment_address ]]; then
    out=$(mktemp -d "$CARGO_TARGET_DIR/client-shots.XXXXXXXX")
fi
if [[ $check_deps == false ]]; then mkdir -p "$out"; fi
if [[ -n ${FUZUKUE_SHOT_DEVELOPMENT:-} ]]; then
    # Prepare a checked, offline worker result for deterministic delivery
    # while the user is typing. Never execute anything from a chat message.
    sample="$run/Yulang"
    mkdir -p "$sample/src"
    cp "$root/tests/shots/fixtures/inner_wins.rs" "$sample/"
    cat > "$sample/before.rs" <<'RUST'
pub fn lookup(names: &[&str], key: &str) -> Option<usize> {
    names.iter().position(|name| *name == key)
}
RUST
    cp "$sample/before.rs" "$sample/src/resolve.rs"
    rustc --edition 2021 --test "$sample/inner_wins.rs" -o "$sample/test"
    if "$sample/test" > "$out/resolver-before.log" 2>&1; then
        echo 'Expected the synthetic shadowing regression to fail before the fix' >&2
        exit 1
    fi
    grep -F 'test inner_wins ... FAILED' "$out/resolver-before.log" >&2
    sed 's/\.position(/.rposition(/' "$sample/before.rs" > "$sample/src/resolve.rs"
    rustc --edition 2021 --test "$sample/inner_wins.rs" -o "$sample/test"
    "$sample/test" > "$out/resolver.log" 2>&1
    grep -F 'test inner_wins ... ok' "$out/resolver.log" >&2
    cp "$sample/src/resolve.rs" "$out/resolve.rs"
fi
chmod 700 "$run/runtime"
copy_fixture() {
    local source=$1 destination_root=$2 destination link
    mkdir "$destination_root"
    tar -C "$source" --exclude=.git --exclude=.lake --exclude=target -cf - . | tar -C "$destination_root" -xf -
    # A preserved symlink may refer to the source checkout (even through a chain).
    while IFS= read -r -d '' link; do
        destination=$(realpath -m -- "$link")
        if [[ $destination != "$destination_root" && $destination != "$destination_root/"* ]]; then
            rm -- "$link"
        fi
    done < <(find "$destination_root" -type l -print0)
}

# Minimal Linux installs may ship the runtime sonames without the development
# packages' unversioned linker names. Supply aliases only for this invocation.
for entry in xcb:1 xkbcommon:0 xkbcommon-x11:0; do
    name=lib${entry%:*}.so
    [[ $(cc -print-file-name="$name") == "$name" ]] || continue
    soname=$name.${entry#*:}
    installed=$(cc -print-file-name="$soname")
    if [[ ! -f $installed ]]; then
        echo "Missing runtime library $soname. See docs/headless.md." >&2
        exit 2
    fi
    ln -s "$(realpath "$installed")" "$run/link/$name"
done

# Restrict font discovery to the same named Linux fonts on each machine.
for font in \
    /usr/share/fonts/opentype/ipaexfont-gothic/ipaexg.ttf \
    /usr/share/fonts/opentype/ipaexfont-mincho/ipaexm.ttf \
    /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf \
    /usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf \
    /usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf \
    /usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf \
    /usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf; do
    [[ -f $font && -r $font ]] || { echo "Missing or unreadable capture font $font. See docs/headless.md." >&2; exit 2; }
    ln -s "$font" "$run/fonts/"
done

# Check the software renderer before starting a build or fixture server.
icd=${FUZUKUE_SHOT_VK_DRIVER:-}
if [[ -z $icd ]]; then
    for candidate in /usr/share/vulkan/icd.d/lvp*.json; do
        if [[ -r $candidate ]]; then icd=$candidate; break; fi
    done
fi
[[ -f $icd && -r $icd ]] || { echo "Mesa Lavapipe Vulkan ICD is missing. See docs/headless.md." >&2; exit 2; }
capture=(xvfb-run -a -e "$run/xvfb.log" -s "-screen 0 3840x2160x24 -dpi 96 -nolisten tcp -noreset")
if [[ $check_deps == true ]]; then
    HOME="$run/home" TMPDIR="$run/tmp" "${capture[@]}" xdpyinfo >/dev/null
    echo "Required capture fonts are readable, Lavapipe ICD found at $icd, Xvfb display ready."
    exit 0
fi

for face in Sans-Oblique Sans-BoldOblique Serif-Italic Serif-BoldItalic SansMono-Bold SansMono-Oblique SansMono-BoldOblique; do
    font=/usr/share/fonts/truetype/dejavu/DejaVu$face.ttf
    if [[ -f $font ]]; then
        ln -s "$font" "$run/fonts/"
    fi
done
cat >"$run/fonts.conf" <<FONTS
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <dir>$run/fonts</dir>
  <cachedir>$run/cache/fontconfig</cachedir>
  <alias><family>sans-serif</family><prefer><family>DejaVu Sans</family><family>IPAexGothic</family></prefer></alias>
  <alias><family>serif</family><prefer><family>DejaVu Serif</family><family>IPAexMincho</family></prefer></alias>
  <alias><family>monospace</family><prefer><family>DejaVu Sans Mono</family></prefer></alias>
</fontconfig>
FONTS
cat >"$run/settings.toml" <<'SETTINGS'
ui_font = "IPAexGothic"
reading_font = "IPAexMincho"
code_font = "DejaVu Sans Mono"
SETTINGS

client_target=$(bash scripts/worker-cargo.sh --target-path)
export FUZUKUE_WORKER_TARGET_DIR="$client_target"
profile=debug
build_flags=()
if [[ $editor_fixture == true && ${FUZUKUE_SHOT_EDITOR_RELEASE:-} == 1 ]]; then
    profile=release
    build_flags+=(--release)
fi
# The MCP audit and prompt profiles use the exact binaries pinned by the parent shot.
mcp_bins=
if [[ $rename_fixture == true && ${FUZUKUE_SHOT_FOLDER_ACTIONS:-} == 1 && ${FUZUKUE_SHOT_MCP:-} == 1 ]]; then
    mcp_bins=${FUZUKUE_SHOT_MCP_BINS:-}
fi
reuse_mcp=false
if [[ -n $mcp_bins && ( -n ${FUZUKUE_SHOT_MCP_PROMPT:-} || -n ${FUZUKUE_SHOT_MCP_AUDIT:-} ) ]]; then
    reuse_mcp=true
    client=$mcp_bins/fuzukue-client
else
    RUST_FONTCONFIG_DLOPEN=1 LIBRARY_PATH="$run/link${LIBRARY_PATH:+:$LIBRARY_PATH}" \
        bash scripts/worker-cargo.sh build --locked "${build_flags[@]}" --manifest-path "$root/crates/fuzukue/Cargo.toml" \
            --features headless-shot,fuzukue-client --bin fuzukue-client >&2
    client=$client_target/$profile/fuzukue-client
fi
# Another Toryo job can replace the shared client while we build the fixture server.
if [[ ( $stem == fuzukue-client || $editor_fixture == true || $rename_fixture == true ) && $client_target == /build/target && -z $attachment_address ]]; then
    pinned_client=$(mktemp "$client_target/shot-client.XXXXXXXX")
    ln -f -- "$client" "$pinned_client"
    client=$pinned_client
fi

if [[ -n $attachment_address ]]; then
    address=$attachment_address
elif [[ $latency_fixture == true ]]; then
    bash "$root/scripts/worker-cargo.sh" build --locked -p fuzukue-server >&2
    export FUZUKUE_SHOT_TAB_PROFILE=1
    python3 "$root/tests/shots/tab-latency.py" "$client_target/debug/fuzukue-server" "$run" >"$run/server.log" 2>&1 &
    server=$!
    server_group=$server
elif [[ $restart_fixture == true ]]; then
    bash "$root/scripts/worker-cargo.sh" build --locked --manifest-path "$root/Cargo.toml" \
        -p fuzukue-server -p toryo-core --bins >&2
    # The scenario starts and restarts its own servers; this address stays unused.
    address=127.0.0.1:9
elif [[ $rename_fixture == true ]]; then
    if [[ $reuse_mcp == false ]]; then
        bash "$root/scripts/worker-cargo.sh" build --locked --manifest-path "$root/Cargo.toml" \
            -p fuzukue-server -p toryo-core --bins >&2
        if [[ -n $mcp_bins ]]; then
            ln -- "$client" "$mcp_bins/fuzukue-client"
            ln -- "$client_target/debug/"{fuzukue-server,toryo-server,toryo} "$mcp_bins/"
        fi
    fi
    launcher=(setsid)
    if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then launcher=(); fi
    "${launcher[@]}" python3 "$root/tests/shots/document-rename-fixture.py" "${mcp_bins:-$client_target/debug}" "$run" >"$run/server.log" 2>&1 &
    server=$!
    if ((${#launcher[@]})); then server_group=-$server; else server_group=$server; fi
elif [[ $mode == fuzukue-client ]]; then
    server_target=$client_target
    bash "$root/scripts/worker-cargo.sh" build --locked "${build_flags[@]}" --manifest-path "$root/Cargo.toml" -p fuzukue-server >&2
    fixture_documents=
    if [[ $tabs_fixture == true ]]; then
        copy_fixture "$root/examples/rich-document" "$run/document"
        fixture_documents=$run/document
    elif [[ $editor_fixture == true ]]; then
        if [[ -n ${FUZUKUE_SHOT_MATH_AUDIT:-} ]]; then
            copy_fixture "$FUZUKUE_SHOT_MATH_AUDIT" "$run/document"
        else
            mkdir -p "$run/document"
        fi
        fixture_documents=$run/document
    elif [[ -n $desk_path || ${FUZUKUE_SHOT_GROUPS:-} == day ]]; then
        mkdir "$run/document"
        fixture_documents=$run/document
    elif [[ -z $attachment_address ]]; then
        mkdir -p "$run/document/notes/chapter2" "$run/document/notes/chapter10"
        fixture_documents=$run/document
        cp -- "$root/.gitignore" "$root/AGENTS.md" "$root/CLAUDE.md" "$fixture_documents/"
        printf '# Field notes\n' > "$fixture_documents/notes/chapter2/field-notes.md"
        if [[ ${FUZUKUE_SHOT_CHAT_LINKS:-} == 1 ]]; then
            printf '# Delivery\n\nRead from the fixture server.\n' > "$fixture_documents/DELIVERY.md"
            cp -- "$root/crates/fuzukue/assets/app-icon/linux/window-icon.png" "$fixture_documents/図 1.png"
            mkdir -p "$fixture_documents/target/job-sample/ja"
            cp -- "$fixture_documents/図 1.png" "$fixture_documents/target/job-sample/ja/comment-review.png"
            # Exercise the real desktop launcher without a browser, WSL interop or fallbacks.
            mkdir "$run/browser"
            ln -s "$(command -v import)" "$run/browser/import"
            cat >"$run/browser/xdg-open" <<'BROWSER'
#!/bin/sh
printf '%s\n' "$@" >> "$FUZUKUE_SHOT_BROWSER_LOG"
[ "$1" != 'https://example.invalid/failure' ]
BROWSER
            chmod +x "$run/browser/xdg-open"
        fi
    fi
    if [[ -n $fixture_documents && ${FUZUKUE_SHOT_FILES:-} == 1 ]]; then
        export FUZUKUE_SHOT_FILES_DIR="観測 Notes"
        notes="$fixture_documents/$FUZUKUE_SHOT_FILES_DIR"
        mkdir -p "$notes/Archive"
        fixture="$root/tests/fixtures/reading-companion/synthetic/note"
        if [[ ${FUZUKUE_SHOT_SUPPLEMENTS:-} == 1 ]]; then
            cp "$root/tests/fixtures/paper/glasswing.pdf" "$notes/glasswing.pdf"
        fi
        cp "$fixture/main.pdf" "$notes/main.pdf"
        cp "$fixture/main.study.json" "$notes/main.study.json"
        cp "$fixture/averages.txt" "$notes/text-averages.txt"
        cp "$fixture/averages.study.json" "$notes/text-averages.study.json"
        printf 'Field notes

The north ridge survey is complete.
座標と観測時刻を記録した。
' > "$notes/field-notes2.txt"
        printf 'Pending observations
' > "$notes/field-notes10.txt"
    fi
    if [[ -n $fixture_documents ]]; then
        git -C "$fixture_documents" init --quiet --template=
        if [[ $desk_path == home || ${FUZUKUE_SHOT_GROUPS:-} == day ]]; then
            # A disposable nested repository. The client never probes for .git.
            git -C "$fixture_documents" init --quiet --template= Yulang
        fi
    fi
    if [[ $tabs_fixture == false && $editor_fixture == false ]]; then
        python3 - "$run/state/fuzukue-server.json" <<'PYTHON'
import json
import sys
import time

now = int(time.time())
def window(name, minutes, remaining, seconds):
    return dict(name=name, minutes=minutes, remaining_percent=remaining,
                observed_at=now - 180, resets_at=now + seconds)

with open(sys.argv[1], "w") as file:
    json.dump(dict(next_id=0, threads=[], rate_limits=[
        dict(provider="claude", windows=[window("five_hour", 300, 12, 7800),
                                         window("seven_day", 10080, 38, 280800)]),
        dict(provider="codex", windows=[window("five_hour", 300, 91, 6600),
                                        window("seven_day", 10080, 72, 367200)]),
    ]), file)
PYTHON
    fi
    fixture_options=()
    if [[ $editor_fixture == true && ${FUZUKUE_SHOT_MANUSCRIPT_COMMENTS:-} == 1 ]]; then
        fixture_options+=(FUZUKUE_SHOT_RESEARCH=1)
    fi
    if [[ $editor_fixture == true && ${FUZUKUE_SHOT_TORYO_WORKSPACE:-} == 1 ]]; then
        python3 "$root/tests/shots/document-rename-fixture.py" "$server_target/$profile" "$run" --workspace-editor >"$run/server.log" 2>&1 &
    else
        env "${fixture_options[@]}" FUZUKUE_SERVER_FIXTURE_ADDRESS=127.0.0.1:0 FUZUKUE_SERVER_FIXTURE_EVENT_INTERVAL_MS=400 \
            FUZUKUE_SERVER_FIXTURE_DOCUMENTS="$fixture_documents" \
            FUZUKUE_SERVER_FIXTURE_LEGACY_ROOTS="$tabs_fixture" \
            FUZUKUE_SHOT_SAVE_OUTCOME="$run/save-outcome.json" \
            "$server_target/$profile/fuzukue-server" "$run/state/fuzukue-server.json" >"$run/server.log" 2>&1 &
    fi
    server=$!
    server_group=$server
fi

if [[ -n $server ]]; then
    address=
    for _ in {1..150}; do
        if [[ -f "$run/server.log" ]]; then
            address=$(sed -nE 's/.*listening on (127\.0\.0\.1:[0-9]+).*/\1/p' "$run/server.log")
        fi
        [[ -z $address ]] || break
        kill -0 "$server" 2>/dev/null || break
        sleep 0.1
    done
    [[ -n $address ]] || { echo "Fixture server did not start." >&2; exit 1; }
fi

# No user's DISPLAY or Wayland socket is used.
(
    unset FUZUKUE_CLIENT_STATE_DIR
    unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET FUZUKUE_SELECT FUZUKUE_AUTOPROMPT FUZUKUE_ISSUE FUZUKUE_PAPER FUZUKUE_READ FUZUKUE_PDF FUZUKUE_THEME
    export HOME="$run/home" TMPDIR="$run/tmp" XDG_RUNTIME_DIR="$run/runtime" XDG_CONFIG_HOME="$run/config"
    export XDG_CACHE_HOME="$run/cache" XDG_DATA_HOME="$run/data" XDG_STATE_HOME="$run/state"
    export FONTCONFIG_FILE="$run/fonts.conf" VK_DRIVER_FILES="$icd" LANG=C.UTF-8 LC_ALL=C.UTF-8
    unset LABO_SELECT LABO_AUTOPROMPT LABO_ISSUE LABO_PAPER LABO_READ LABO_PDF LABO_THEME
    export FUZUKUE_SHOT_XVFB=1 FUZUKUE_SHOT_SETTINGS="$run/settings.toml"
    if [[ $mode == fuzukue-client ]]; then
        capture+=(sh -c 'python3 "$1" || exit 1; shift; exec "$@"' shot-display
            "$root/tests/shots/x11-client-decorations.py")
        if [[ -d $run/browser ]]; then
            capture+=(env PATH="$run/browser" FUZUKUE_SHOT_BROWSER_LOG="$run/browser.log")
        fi
        capture+=("$client")
    else
        capture+=(sh -c 'xdpyinfo >/dev/null || exit 1; exec "$@"' shot-display "$client")
    fi
    if [[ -n $reader_corpus ]]; then
        capture+=(--headless-document "$reader_corpus" "$out")
    elif [[ ${reader_fixture:-false} == true ]]; then
        cp "$root/tests/shots/fixtures/rich-document-reader.md" "$run/document.md"
        cp "$root/tests/shots/fixtures/rich-document-reader-linked.md" "$run/reader-linked.md"
        capture+=(--headless-document "$run/document.md" "$out")
    elif [[ $mode == rich-document ]]; then
        copy_fixture "$root/examples/rich-document" "$run/document"
        # Leave room to scroll the sticky grid entirely past the viewport.
        for _ in {1..40}; do printf '\nAdditional fixture paragraph.\n' >> "$run/document/drug-a.md"; done
        capture+=(--headless-document "$run/document/drug-a.md" "$out")
    elif [[ $rename_fixture == true ]]; then
        case ${FUZUKUE_HARNESS_LANG:-en} in
            en) export LANGUAGE=en ;;
            ja) export LANGUAGE=ja ;;
            *) echo "Rename capture expects FUZUKUE_HARNESS_LANG=en or ja" >&2; exit 2 ;;
        esac
        if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then exec >"$FUZUKUE_SHOT_CLIENT_LOG" 2>&1; fi
        if [[ ${FUZUKUE_SHOT_FOLDER_ACTIONS:-} == 1 ]]; then
            export FUZUKUE_SHOT_DOCUMENT_ROOT="$run/document"
            "${capture[@]}" --headless-shot "$out" "$address"
            exit
        fi
        "${capture[@]}" --headless-shot "$out" "$address" --document-rename --document "$run/document/source.md"
        "${capture[@]}" --headless-shot "$out" "$address" --document-rename-restart --document "$run/document/renamed.md"
        exit
    else
        case ${FUZUKUE_HARNESS_LANG:-en} in
            en|ja) export FUZUKUE_HARNESS_LANG=${FUZUKUE_HARNESS_LANG:-en} ;;
            *) echo "Client capture expects FUZUKUE_HARNESS_LANG=en or ja" >&2; exit 2 ;;
        esac
        capture+=(--headless-shot "$out" "$address")
        if [[ -n $attachment_address ]]; then capture+=(--attachments); fi
        if [[ $restart_fixture == true ]]; then
            mkdir "$run/restart"
            unset FUZUKUE_DEV_CONTROL
            export FUZUKUE_SHOT_RESTART_RUN="$run/restart" FUZUKUE_SHOT_RESTART_BIN="$client_target/debug"
        fi
        if [[ -z $attachment_address ]]; then export FUZUKUE_SHOT_DOCUMENT_ROOT="$run/document"; fi
        if [[ $editor_fixture == true ]]; then capture+=(--document-workspace); fi
        if [[ $tabs_fixture == true || $editor_fixture == true ]]; then
            mkdir -p "$XDG_CONFIG_HOME/fuzukue/client"
            selection_root=$run/document
            if [[ $editor_fixture == true ]]; then
                # The startup path maps to a Toryo file without a client-side copy.
                selection_root=$run/client-documents
                export FUZUKUE_SHOT_DOCUMENT_ROOT="$run/document"
                export FUZUKUE_SHOT_SAVE_OUTCOME="$run/save-outcome.json"
            fi
            if [[ $editor_fixture != true || ${FUZUKUE_SHOT_TORYO_WORKSPACE:-} != 1 ]]; then
                python3 - "$selection_root" "$XDG_CONFIG_HOME/fuzukue/client/document-roots.json" <<'PY'
import json
import sys

with open(sys.argv[2], "w") as roots:
    json.dump([{"toryo_id": "fixture-toryo", "root_id": "documents", "path": sys.argv[1]}], roots)
PY
            fi
            if [[ $tabs_fixture == true ]]; then
                capture+=(--document "$run/document/drug-a.md")
            else
                capture+=(--document "$selection_root/introduction.md")
            fi
        fi
    fi
    if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then
        "${capture[@]}" >"$FUZUKUE_SHOT_CLIENT_LOG" 2>&1
    else
        "${capture[@]}"
    fi
    if [[ ${FUZUKUE_SHOT_SUPPLEMENTS:-} == 1 ]]; then
        FUZUKUE_SHOT_SUPPLEMENTS=restart "${capture[@]}"
    elif [[ ${FUZUKUE_SHOT_GROUPS:-} == day ]]; then
        FUZUKUE_SHOT_GROUPS=return "${capture[@]}"
    elif [[ $desk_path == book ]]; then
        FUZUKUE_SHOT_DESK_MORNING=1 "${capture[@]}"
        if [[ ${FUZUKUE_SHOT_PLAN:-} == 1 ]]; then
            FUZUKUE_SHOT_PLAN_REOPEN=1 "${capture[@]}"
        fi
    elif [[ $desk_path == home ]]; then
        FUZUKUE_SHOT_HOME_RESTART=1 "${capture[@]}"
        FUZUKUE_SHOT_HOME_RESTART=2 "${capture[@]}"
        FUZUKUE_SHOT_HOME_RESTART=3 "${capture[@]}"
    elif [[ -n $desk_path ]]; then
        if [[ $desk_path == proof ]]; then
            # Restart with the editor post still unacknowledged and list
            # reads interrupted. The next process must only reconcile it.
            FUZUKUE_SHOT_DESK_RECONNECT=1 "${capture[@]}"
        fi
        # Only the isolated visit time changes. Keep the opaque IDs, cursors,
        # source and server intact between the two real client processes.
        python3 - "$run" <<'PY'
import datetime
import json
import pathlib
import sys

index, = pathlib.Path(sys.argv[1]).glob("**/research-desk/resume-*.json")
visits = json.loads(index.read_text())
evening = datetime.datetime.now().replace(hour=18, minute=40, second=0) - datetime.timedelta(days=1)
for visit in visits:
    visit["time"] = int(evening.timestamp())
index.write_text(json.dumps(visits))
PY
        touch "$run/morning"
        FUZUKUE_SHOT_DESK_MORNING=1 "${capture[@]}"
    elif [[ ${FUZUKUE_SHOT_RESUME:-} == 1 && ${FUZUKUE_SHOT_RESEARCH:-} == 1 && $stem == fuzukue-client && -z $attachment_address ]]; then
        FUZUKUE_SHOT_RESUME_RESTART=1 "${capture[@]}"
    fi
    if [[ $editor_fixture == true && ${FUZUKUE_SHOT_MANUSCRIPT_COMMENTS:-} == 1 ]]; then
        FUZUKUE_SHOT_QUESTION_RESTART=1 "${capture[@]}"
    fi
)
if [[ ${FUZUKUE_SHOT_BREAK:-} == 1 ]]; then
    for stage in yulang insight; do
        for variant in light dark narrow-light narrow-dark; do
            file="$out/break-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ -n ${FUZUKUE_SHOT_DEVELOPMENT:-} ]]; then
    for stage in ready discussion result continued resumed; do
        for suffix in '' -narrow; do
            file="$out/chat-$stage$suffix.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
    for variant in light dark narrow-light narrow-dark; do
        file="$out/chat-break-$variant.png"
        [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
    done
elif [[ ${FUZUKUE_SHOT_NAVIGATION:-} == 1 ]]; then
    # The worker report is scripted. Independently exercise the 18 cases
    # against the exact disposable files the two client processes opened.
    CARGO_BUILD_BUILD_DIR="$run/scope-target" cargo test --offline \
        --manifest-path "$run/document/Yulang/Cargo.toml" --target-dir "$run/scope-target" \
        --test resolver_tests >&2
    for stage in before persistent hidden switcher home cold writing evidence-0 evidence-1 source-0 source-1 revise corrected finished; do
        for suffix in '' -narrow; do
            file="$out/nav-$stage$suffix.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ ${FUZUKUE_SHOT_GROUPS:-} == day ]]; then
    for stage in active updated day return; do
        for variant in light dark narrow-light narrow-dark narrow-research-light narrow-research-dark; do
            file="$out/desk-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ $desk_path == book ]]; then
    if [[ ${FUZUKUE_SHOT_PLAN:-} == 1 ]]; then
        for variant in brief brief-narrow draft draft-narrow review review-narrow; do
            file="$out/textbook-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
        for variant in day day-narrow return return-narrow preview edit review request send reply todo todo-narrow todo-edit todo-edit-narrow changed; do
            file="$out/plan-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    fi
    for stage in day return; do
        for variant in light dark narrow-light narrow-dark outline first second reference readings; do
            file="$out/book-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ $desk_path == home ]]; then
    for stage in empty home projects book; do
        for variant in light dark narrow-light narrow-dark; do
            file="$out/desk-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ -n $desk_path ]]; then
    for stage in entry preview offline working index source morning changed return; do
        for variant in light dark narrow-light narrow-dark; do
            file="$out/$desk_path-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
elif [[ $editor_fixture == true && -n ${FUZUKUE_SHOT_YUMARK_APP:-} ]]; then
    for stage in initial added chat workspaces compact error recovered undo edited draft; do
        [[ -s $out/yumark-app-$stage.png ]] || { echo "Missing Yumark app capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && -n ${FUZUKUE_SHOT_YUMARK_ARTICLE:-} ]]; then
    for stage in split actual second draft error recovered compact companions chapter bibliography discard external sibling-error sibling-recovered; do
        [[ -s $out/yumark-$stage.png ]] || { echo "Missing Yumark capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && -n ${FUZUKUE_SHOT_TEX_PROFILE:-} ]]; then
    [[ -s $out/profile.tsv && -s $out/memory.tsv ]] || { echo "Missing TeX profile" >&2; exit 1; }
elif [[ $editor_fixture == true && -n ${FUZUKUE_SHOT_MATH_AUDIT:-} ]]; then
    [[ -s $out/math.json && -s $out/math.png ]] || { echo "Missing math audit" >&2; exit 1; }
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_MANUSCRIPT_COMMENTS:-} == 1 ]]; then
    for stage in unsaved consent send; do
        for variant in light dark narrow-light narrow-dark; do
            file="$out/comment-$stage-$variant.png"
            [[ -s $file ]] || { echo "Missing $file" >&2; exit 1; }
        done
    done
    for stage in selection draft review narrow stale missing pin-light pin-dark pin-narrow-light pin-narrow-dark linked-light linked-dark linked-narrow-light linked-narrow-dark restart; do
        [[ -s $out/comment-$stage.png ]] || { echo "Missing comment capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_TEX_PDF:-} == 1 ]]; then
    for stage in files output narrow ambiguous missing selected configured; do
        [[ -s $out/tex-pdf-$stage.png ]] || { echo "Missing TeX PDF capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_EDITOR_WRAP:-} == 1 ]]; then
    for editor in markdown manuscript tex; do
        for width in 420 1280; do
            [[ -s $out/$editor-wrap-$width.png ]] || { echo "Missing $editor wrap capture at $width" >&2; exit 1; }
        done
    done
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_TEX_INPUTS:-} == 1 ]]; then
    for stage in files preview math saved; do
        [[ -s $out/paper-input-$stage.png ]] || { echo "Missing split manuscript capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_CITATIONS:-} == 1 ]]; then
    for stage in counts locations jump; do
        [[ -s $out/citation-$stage.png ]] || { echo "Missing citation capture $stage" >&2; exit 1; }
    done
elif [[ $editor_fixture == true && ${FUZUKUE_SHOT_FILES:-} != 1 ]]; then
    for stage in paper-structures paper-structures-narrow paper-item-edit paper-cell-edit \
        paper-structures-reopened paper-inline paper-inline-narrow paper-heading-edit \
        paper-emphasis-edit paper-note-edit paper-label-edit paper-entry-edit \
        paper-inline-reopened oversized-draft reopened; do
        [[ -s $out/$stage.png ]] || { echo "Missing manuscript capture $stage" >&2; exit 1; }
    done
    for stage in slides move swap positioned reopened; do
        [[ -s $out/beamer-$stage.png ]] || { echo "Missing Beamer capture $stage" >&2; exit 1; }
    done
fi
