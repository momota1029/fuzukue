#!/usr/bin/env bash
# Capture the Linux GPUI client on a private virtual display.
set -euo pipefail

usage() {
    echo "usage: scripts/shot.sh [--workspace <second-project-dir>] [--git | --workshop] <project-dir> <scenario.json> [out-dir]" >&2
    echo "       scripts/shot.sh --url ws://host:port/ws <scenario.json> [out-dir]" >&2
    echo "       scripts/shot.sh --check-deps" >&2
    echo "       scripts/shot.sh --fuzukue-client [out-dir]" >&2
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
project=
second_project=
mode=fixture
check_deps=false
attachment_address=
latency_fixture=false
tabs_fixture=false
editor_fixture=false
rename_fixture=false
restart_fixture=false
git_fixture=false
auto_review=0
review_shot=
reader_corpus=
workshop_fixture=false
while [[ $# -gt 0 ]]; do
    case $1 in
        --check-deps)
            [[ $# -eq 1 && $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            check_deps=true
            shift
            break
            ;;
        --fuzukue-client-attachments)
            [[ $# -ge 2 && $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            attachment_address=$2
            shift 2
            break
            ;;
        --fuzukue-client-rename|--fuzukue-client-folder-actions)
            if [[ $1 == --fuzukue-client-folder-actions ]]; then export FUZUKUE_SHOT_FOLDER_ACTIONS=1; fi
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            rename_fixture=true
            shift
            break
            ;;
        --fuzukue-client-restart)
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            restart_fixture=true
            shift
            break
            ;;
        --fuzukue-client-editor)
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            editor_fixture=true
            shift
            break
            ;;
        --fuzukue-client-latency)
            mode=fuzukue-client
            latency_fixture=true
            shift
            break
            ;;
        --fuzukue-client-tabs)
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=fuzukue-client
            tabs_fixture=true
            shift
            break
            ;;
        --rich-document-reader-corpus)
            [[ $# -ge 2 && $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            reader_corpus=$(realpath -e -- "$2")
            [[ -d $reader_corpus ]] || usage
            mode=rich-document
            shift 2
            break
            ;;
        --rich-document-reader)
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=rich-document
            reader_fixture=true
            shift
            break
            ;;
        --fuzukue-client | --rich-document)
            [[ $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
            mode=${1#--}
            shift
            break
            ;;
        --workspace)
            [[ $# -ge 4 && -z $second_project ]] || usage
            second_project=$(realpath -e -- "$2")
            [[ -d $second_project ]] || usage
            shift 2
            ;;
        --git)
            [[ $# -ge 3 && $git_fixture == false && $workshop_fixture == false ]] || usage
            git_fixture=true
            shift
            ;;
        --workshop)
            [[ $# -ge 3 && $workshop_fixture == false && $git_fixture == false ]] || usage
            workshop_fixture=true
            shift
            ;;
        *) break ;;
    esac
done
if [[ $mode == fuzukue-client || $mode == rich-document ]]; then
    [[ $# -le 1 ]] || usage
    stem=$mode
    if [[ ${reader_fixture:-false} == true || -n $reader_corpus ]]; then stem=rich-document-reader; fi
    if [[ $latency_fixture == true ]]; then stem=fuzukue-client-latency; fi
    if [[ $tabs_fixture == true ]]; then stem=fuzukue-client-tabs; fi
    if [[ $editor_fixture == true ]]; then stem=fuzukue-client-editor; fi
    if [[ $rename_fixture == true ]]; then stem=fuzukue-client-rename; fi
    if [[ ${FUZUKUE_SHOT_FOLDER_ACTIONS:-} == 1 ]]; then stem=fuzukue-client-folder-actions; fi
    if [[ $restart_fixture == true ]]; then stem=fuzukue-client-restart; fi
else
    if [[ ${1:-} == --url ]]; then
        [[ $# -ge 3 && $git_fixture == false && $workshop_fixture == false && -z $second_project ]] || usage
        url=$2
        mode=read-only
        shift 2
    else
        [[ $# -ge 2 ]] || usage
        project=$(realpath -e -- "$1")
        [[ -d $project ]] || usage
        shift
    fi
    [[ $# -ge 1 && $# -le 2 ]] || usage
    scenario=$(realpath -e -- "$1")
    [[ -f $scenario ]] || usage
    stem=${scenario##*/}
    shift
fi
temp_root=$(realpath -m -- "${TMPDIR:-/tmp}")
out=$(realpath -m -- "${1:-$temp_root/lab-shots/${stem%.json}}")
for source in "$project" "$second_project"; do
    [[ -n $source ]] || continue
    if [[ $out == "$source" || $out == "${source%/}/"* ]]; then
        echo "Choose an output directory outside the original project." >&2
        exit 2
    fi
    if [[ $temp_root == "$source" || $temp_root == "${source%/}/"* ]]; then
        echo "The project directory must not contain the temporary workspace $temp_root." >&2
        exit 2
    fi
done

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
source "$root/scripts/compat-env.sh"
fuzukue_legacy_env FUZUKUE_HARNESS_LANG FUZUKUE_SHOT_VK_DRIVER
source "$root/scripts/shot-fixture.sh"
[[ $(uname -s) == Linux ]] || { echo "shot.sh requires Linux." >&2; exit 2; }
command -v python3 >/dev/null || { echo "Missing dependency: python3" >&2; exit 2; }
# Check before creating files or building. Linux Xvfb uses an abstract Unix socket.
python3 - "$mode" <<'PYTHON'
import os
import socket
import sys

try:
    if sys.argv[1] in ("fixture", "fuzukue-client"):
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
for program in cargo cc setsid xvfb-run Xvfb xauth xdpyinfo import; do
    command -v "$program" >/dev/null || { echo "Missing dependency: $program" >&2; exit 2; }
done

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
    fi
    if (( result != 0 )) && [[ -s $run/xvfb.log ]]; then tail -n 20 "$run/xvfb.log" >&2; fi
    if [[ -n $pinned_client ]]; then rm -f -- "$pinned_client"; fi
    rm -rf -- "$run"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$run"/{bin,cache,config,data,fonts,home,link,runtime,state,tmp}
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

if [[ $mode == fixture ]]; then
    copy_fixture "$project" "$run/home/project"
    if [[ -n $second_project ]]; then
        copy_fixture "$second_project" "$run/home/workspace-other"
    fi
    prepare_shot_git_fixture "$run" "$root" "$scenario" "$git_fixture" "$workshop_fixture"
    cp "$root/tests/shots/"{claude,codex} "$run/bin/"
    cp "$root/tests/shots/fixtures/question-card.json" "$run/bin/question-card-input.json"
    cp "$root/tests/shots/fixtures/"{xml-components,ui-kit}.md "$run/bin/"
    # The change history keeps a shadow git repository in the server state.
    git_program=$(command -v git) || { echo "Missing dependency: git" >&2; exit 2; }
    [[ -e $run/bin/git ]] || ln -s "$git_program" "$run/bin/git"
    if shot_scenario_uses "$scenario" measure_source_cards || shot_scenario_uses "$scenario" wait_source_card; then
        env -i PATH="$run/bin" HOME="$run/home" GIT_CONFIG_NOSYSTEM=1 \
            git -C "$run/home/project" init -q
    fi
    if [[ $stem == source-cards.json && ! -e $run/home/project/main.pdf ]]; then
        cp "$root/crates/secretaire/tests/fixtures/pdf-audit/valid.pdf" "$run/home/project/main.pdf"
    fi
    ln -s "$(command -v python3)" "$run/bin/python3"
    if python3 -c 'import json,sys; sys.exit(json.load(open(sys.argv[1])).get("auto_review") is not True)' "$scenario"; then
        auto_review=1
        review_shot=1
    fi
    if shot_scenario_uses "$scenario" build_paper || shot_scenario_uses "$scenario" wait_tex_build; then
        for program in latexmk uplatex dvipdfmx pdflatex pdfinfo kpsewhich; do
            executable=$(command -v "$program") || { echo "Missing PDF build dependency: $program" >&2; exit 2; }
            ln -s "$executable" "$run/bin/$program"
        done
    fi
    if shot_scenario_uses "$scenario" click_pdf_card; then
        executable=$(command -v pdfinfo) || { echo "Missing PDF navigation dependency: pdfinfo" >&2; exit 2; }
        [[ -e $run/bin/pdfinfo ]] || ln -s "$executable" "$run/bin/pdfinfo"
        if executable=$(command -v synctex); then
            ln -s "$executable" "$run/bin/synctex"
        fi
    fi
fi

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

target_directory() {
    local destination
    destination=$(cargo metadata --locked --no-deps --format-version 1 --manifest-path "$1" |
        python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
    destination=$(realpath -m "$destination")
    if [[ -n $project && ( $destination == "$project" || $destination == "$project/"* ) ]] ||
        [[ -n $second_project && ( $destination == "$second_project" || $destination == "$second_project/"* ) ]]; then
        destination=$run/build
    fi
    printf '%s\n' "$destination"
}
client_manifest=$root/crates/fuzukue/Cargo.toml
client_bin=fuzukue
client_features=headless-shot
if [[ $mode == fuzukue-client || $mode == rich-document ]]; then
    client_bin=fuzukue-client
    client_features+=,fuzukue-client
    client_target=$(cd "$root" && bash scripts/worker-cargo.sh --target-path)
    export FUZUKUE_WORKER_TARGET_DIR="$client_target"
    RUST_FONTCONFIG_DLOPEN=1 LIBRARY_PATH="$run/link${LIBRARY_PATH:+:$LIBRARY_PATH}" \
        bash "$root/scripts/worker-cargo.sh" build --locked --manifest-path "$client_manifest" \
            --features "$client_features" --bin "$client_bin" >&2
else
    client_target=$(target_directory "$client_manifest")
    RUST_FONTCONFIG_DLOPEN=1 LIBRARY_PATH="$run/link${LIBRARY_PATH:+:$LIBRARY_PATH}" \
        cargo build --locked --manifest-path "$client_manifest" --target-dir "$client_target" \
            --features "$client_features" --bin "$client_bin" >&2
fi
client=$client_target/debug/$client_bin
# Another Toryo job can replace the shared client while we build the fixture server.
if [[ ( $stem == fuzukue-client || $editor_fixture == true ) && $client_target == /build/target && -z $attachment_address ]]; then
    pinned_client=$(mktemp "$client_target/shot-client.XXXXXXXX")
    ln -f -- "$client" "$pinned_client"
    client=$pinned_client
fi

if [[ $mode == fixture ]]; then
    server_manifest=$root/Cargo.toml
    server_target=$(target_directory "$server_manifest")
    cargo build --locked --manifest-path "$server_manifest" --target-dir "$server_target" -p secretaire >&2
    server_bin=$server_target/debug/secretaire
    if [[ $stem == workspace-requests.json ]]; then
        FUZUKUE_SHOT_FIXTURE_TOKEN=$(env -i PATH="$run/bin" HOME="$run/home" TMPDIR="$run/tmp" \
            XDG_CONFIG_HOME="$run/config" XDG_STATE_HOME="$run/state" \
            "$server_bin" device add screenshot --project "$run/home/project")
    fi
    # The server's PATH contains the fixture CLIs and, for build_paper, the selected TeX tools.
    launcher=(setsid)
    # The MCP runner owns the entire process group, including the fixture server.
    if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then launcher=(); fi
    "${launcher[@]}" env -i PATH="$run/bin" HOME="$run/home" TMPDIR="$run/tmp" LANG=C.UTF-8 \
        XDG_CONFIG_HOME="$run/config" XDG_STATE_HOME="$run/state" \
        FUZUKUE_HARNESS_LANG="${FUZUKUE_HARNESS_LANG:-en}" FUZUKUE_ADDR=127.0.0.1:0 FUZUKUE_AUTO_REVIEW="$auto_review" FUZUKUE_AUTO_BUILD=0 FUZUKUE_APPROVALS=ask FUZUKUE_CODEX_SHOT=1 FUZUKUE_REVIEW_SHOT="$review_shot" \
        RUST_LOG=secretaire=info NO_COLOR=1 \
        "$server_bin" "$run/home/project" >"$run/server.log" 2>&1 &
    server=$!
    if ((${#launcher[@]})); then server_group=-$server; else server_group=$server; fi
elif [[ $mode == fuzukue-client && -n $attachment_address ]]; then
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
    bash "$root/scripts/worker-cargo.sh" build --locked --manifest-path "$root/Cargo.toml" \
        -p fuzukue-server -p toryo-core --bins >&2
    launcher=(setsid)
    if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then launcher=(); fi
    "${launcher[@]}" python3 "$root/tests/shots/document-rename-fixture.py" "$client_target/debug" "$run" >"$run/server.log" 2>&1 &
    server=$!
    if ((${#launcher[@]})); then server_group=-$server; else server_group=$server; fi
elif [[ $mode == fuzukue-client ]]; then
    server_target=$client_target
    bash "$root/scripts/worker-cargo.sh" build --locked --manifest-path "$root/Cargo.toml" -p fuzukue-server >&2
    fixture_documents=
    if [[ $tabs_fixture == true ]]; then
        copy_fixture "$root/examples/rich-document" "$run/document"
        fixture_documents=$run/document
    elif [[ $editor_fixture == true ]]; then
        mkdir -p "$run/document"
        fixture_documents=$run/document
    elif [[ -z $attachment_address ]]; then
        mkdir -p "$run/document/notes/chapter2" "$run/document/notes/chapter10"
        fixture_documents=$run/document
        cp -- "$root/.gitignore" "$root/AGENTS.md" "$root/CLAUDE.md" "$fixture_documents/"
        printf '# Field notes\n' > "$fixture_documents/notes/chapter2/field-notes.md"
        if [[ ${FUZUKUE_SHOT_CHAT_LINKS:-} == 1 ]]; then
            printf '# Delivery\n\nRead from the fixture server.\n' > "$fixture_documents/DELIVERY.md"
            cp -- "$root/crates/fuzukue/assets/app-icon/linux/window-icon.png" "$fixture_documents/図 1.png"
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
        printf 'Field notes

The north ridge survey is complete.
座標と観測時刻を記録した。
' > "$notes/field-notes2.txt"
        printf 'Pending observations
' > "$notes/field-notes10.txt"
    fi
    legacy_fixture_roots=$tabs_fixture
    if [[ -n $fixture_documents && ${FUZUKUE_SHOT_LITERATURE:-} == 1 ]]; then
        legacy_fixture_roots=true
        python3 -I -B "$root/scripts/test-literature-index.py" --shot-fixture "$fixture_documents/Lantern"
    fi
    if [[ -n $fixture_documents ]]; then
        git -C "$fixture_documents" init --quiet --template=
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
    env FUZUKUE_SERVER_FIXTURE_ADDRESS=127.0.0.1:0 FUZUKUE_SERVER_FIXTURE_EVENT_INTERVAL_MS=400 \
        FUZUKUE_SERVER_FIXTURE_DOCUMENTS="$fixture_documents" \
        FUZUKUE_SERVER_FIXTURE_LEGACY_ROOTS="$legacy_fixture_roots" \
        FUZUKUE_SHOT_SAVE_OUTCOME="$run/save-outcome.json" \
        "$server_target/debug/fuzukue-server" "$run/state/fuzukue-server.json" >"$run/server.log" 2>&1 &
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
    url=ws://$address/ws
else
    export FUZUKUE_SHOT_TOKEN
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
    export FUZUKUE_SHOT_FIXTURE_TOKEN="${FUZUKUE_SHOT_FIXTURE_TOKEN:-}"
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
    elif [[ $mode == fuzukue-client ]]; then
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
            python3 - "$selection_root" "$XDG_CONFIG_HOME/fuzukue/client/document-roots.json" <<'PY'
import json
import sys

with open(sys.argv[2], "w") as roots:
    json.dump([{"toryo_id": "fixture-toryo", "root_id": "documents", "path": sys.argv[1]}], roots)
PY
            if [[ $tabs_fixture == true ]]; then
                capture+=(--document "$run/document/drug-a.md")
            else
                capture+=(--document "$selection_root/introduction.md")
            fi
        fi
    else
        capture+=(--headless-shot "$scenario" "$out" "$url" "$mode")
    fi
    if [[ -n ${FUZUKUE_SHOT_CLIENT_LOG:-} ]]; then
        "${capture[@]}" >"$FUZUKUE_SHOT_CLIENT_LOG" 2>&1
    else
        "${capture[@]}"
    fi
)
if [[ $editor_fixture == true && ${FUZUKUE_SHOT_FILES:-} != 1 ]]; then
    for stage in slides move swap positioned reopened; do
        [[ -s $out/beamer-$stage.png ]] || { echo "Missing Beamer capture $stage" >&2; exit 1; }
    done
fi
