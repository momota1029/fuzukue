#!/bin/sh
# Keep all work inside the function. The final compound must also parse in full.
install_fuzukue() (
    set -u
    umask 077
    incoming_path=${PATH:-}
    PATH=/usr/bin:/bin:/usr/sbin:/sbin
    export PATH
    locale=${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}
    if [ -z "$locale" ]; then locale=$(defaults read -g AppleLocale 2>/dev/null) || locale=; fi
    say() {
        case $locale in ja*) printf '%s\n' "$1" ;; *) printf '%s\n' "$2" ;; esac
    }
    fail() { say "$@" >&2; exit 1; }
    usage() {
        say '使い方：sh install.sh [--v2] [--uninstall]（macOS）' 'Usage: sh install.sh [--v2] [--uninstall] (macOS)'
    }
    mode=install fixture= stage_only=false skip_agents=false port=7878
    while [ "$#" -gt 0 ]; do
        case $1 in
            --uninstall) mode=uninstall ;;
            --v2) : ;;
            --help) usage; exit 0 ;;
            --fixture) shift; fixture=${1:-}; [ -n "$fixture" ] || exit 2 ;;
            --stage-only) stage_only=true ;;
            --skip-agents) skip_agents=true ;;
            --test-port) shift; port=${1:-} ;;
            *) usage >&2; exit 2 ;;
        esac
        shift
    done
    if [ -z "$fixture" ] && { "$stage_only" || "$skip_agents" || [ "$port" != 7878 ]; }; then
        usage >&2
        exit 2
    fi
    case $port in ''|*[!0-9]*) exit 2 ;; esac
    [ "$port" -ge 1024 ] && [ "$port" -le 65535 ] || exit 2
    os=$(uname -s)
    case $os in
        Darwin)
            os_version=$(sw_vers -productVersion)
            [ "${os_version%%.*}" -ge 15 ] 2>/dev/null ||
                fail 'macOS 15 以降が必要です。「システム設定」の「ソフトウェアアップデート」を開いてください。' \
                     'macOS 15 or later is required. Open Software Update in System Settings.'
            ;;
        *) fail 'Mac 用の配布版です。Linux では開発版の導入手順を参照してください。' \
                'This bundle is for Mac. See the Dev installation guide for Linux.' ;;
    esac
    uid=$(id -u)
    [ "$uid" != 0 ] ||
        fail 'ふだん使うアカウントで、sudo を付けずに実行してください。' 'Run this from your own account without sudo.'
    case ${HOME:-} in /*) ;; *) exit 1 ;; esac
    case $os in
        Darwin)
            case "$(uname -m):$(sysctl -n hw.optional.arm64 2>/dev/null)" in
                arm64:*|x86_64:1) platform=macos-aarch64 ;;
                x86_64:*) platform=macos-x86_64 ;;
                *) fail 'この Mac に対応する配布版がありません。' 'There is no package for this Mac.' ;;
            esac
            ;;
    esac
    applications="$HOME/Applications"
    agents="$HOME/Library/LaunchAgents"
    logs="$HOME/Library/Logs/fuzukue/v2"
    bundle_id=com.fuzukue.v2
    base="$HOME/Library/Application Support/fuzukue/v2"
    app="$applications/fuzukue-v2.app"
    project="$HOME/fuzukue-v2-project"
    server_label=$bundle_id.server
    server_unit="$agents/$server_label.plist"
    domain="gui/$uid"
    if [ -n "$fixture" ]; then
        fixture=$(cd "$fixture" && pwd -P) || exit 2
    else
        # Use the same system developer-tools selection as the LaunchAgent.
        unset DEVELOPER_DIR
    fi

    local_error() {
        fail '準備を完了できませんでした。同じインストールコマンドをもう一度実行してください。' \
             'Setup could not finish. Run the same install command again.'
    }
    verify_error() {
        fail '配布ファイルを確認できませんでした。配布元の GitHub Releases ページで公開状況を確認してください。' \
             'The release files could not be verified. Check the project’s GitHub Releases page.'
    }
    occupied_error() {
        fail '別の fuzukue が動いています。そちらを終了してからもう一度実行してください。' \
             'Another fuzukue is running. Stop it and run the installer again.'
    }

    # Only offline CI uses a local archive. Production uses the signed index below.
    fixture_package() {
        [ -f "$fixture/release" ] && read -r tag commit < "$fixture/release" ||
            fail '検証用パッケージがありません。' 'No eligible v2 package.'
        case $tag in v[0-9]*) ;; *) verify_error ;; esac
        case $tag in *[!A-Za-z0-9.-]*) verify_error ;; esac
        name="fuzukue-v2-$tag-$platform.tar.gz"
        cp "$fixture/$name" "$work/$name" || verify_error
        expected=$(awk -v name="$name" '$2 == name { hash=$1; n++ } END { if (n != 1) exit 1; print hash }' \
            "$fixture/SHA256SUMS-macos") || verify_error
        actual=$(shasum -a 256 < "$work/$name") || verify_error
        [ "${actual%% *}" = "$expected" ] || verify_error
    }
    unpack() {
        archive="$work/fuzukue-v2-$tag-$platform.tar.gz"
        tar -tzf "$archive" > "$work/names" 2>/dev/null &&
            tar -tvzf "$archive" > "$work/entries" 2>/dev/null || verify_error
        # Release archives have simple ASCII paths, no links, and exactly one bundle.
        awk '$0 !~ /^fuzukue[.]app(\/[A-Za-z0-9_][A-Za-z0-9_.-]*)*\/?$/ || seen[$0]++ { exit 1 }' \
            "$work/names" || verify_error
        awk 'substr($0,1,1) !~ /^[-d]$/ || / link to / { exit 1 }' "$work/entries" || verify_error
        tar -xzf "$archive" -C "$work" 2>/dev/null || verify_error
        bundle="$work/fuzukue.app"
        [ "$(plist CFBundleIdentifier "$bundle/Contents/Info.plist")" = "$bundle_id" ] &&
            [ "$(plist CFBundleIconFile "$bundle/Contents/Info.plist")" = fuzukue.icns ] &&
            [ "$(plist FuzukueReleaseTag "$bundle/Contents/Info.plist")" = "$tag" ] &&
            [ "$(plist FuzukueReleaseCommit "$bundle/Contents/Info.plist")" = "$commit" ] &&
            [ -s "$bundle/Contents/Resources/fuzukue.icns" ] &&
            [ -f "$bundle/Contents/Resources/install.sh" ] &&
            [ -x "$bundle/Contents/Resources/bin/git" ] &&
            codesign --verify --strict "$bundle" 2>/dev/null || verify_error
        [ "$(plist CFBundleExecutable "$bundle/Contents/Info.plist")" = fuzukue-client ] &&
            [ -s "$bundle/Contents/Resources/start-v2.sh" ] || verify_error
        for binary in fuzukue-client fuzukue-server toryo-server toryo fuzukue-git-watch; do
            exe="$bundle/Contents/MacOS/$binary"
            [ -f "$exe" ] && [ -x "$exe" ] && codesign --verify --strict "$exe" 2>/dev/null || verify_error
            if [ "$binary" != fuzukue-git-watch ]; then
                [ "$("$exe" --build-id)" = "$commit" ] || verify_error
            fi
        done
    }

    plist() { plutil -extract "$1" raw -o - "$2" 2>/dev/null; }
    owned_unit() { [ "$(plist FuzukueInstaller "$1")" = one-line ]; }
    loaded() { launchctl print "$domain/$1" >/dev/null 2>&1; }
    owned_job() {
        status=$(launchctl print "$domain/$1" 2>/dev/null) || return 1
        printf '%s\n' "$status" | FUZUKUE_UNIT_PATH="$2" awk '
            /^[[:space:]]*path = / {
                sub(/^[[:space:]]*path = /, ""); if ($0 == ENVIRON["FUZUKUE_UNIT_PATH"]) found = 1
            }
            END { exit !found }'
    }
    stop_job() {
        launchctl bootout "$domain/$1" >/dev/null 2>&1 || return 1
        tries=0
        while loaded "$1" && [ "$tries" -lt 85 ]; do
            sleep 1
            tries=$((tries + 1))
        done
        ! loaded "$1"
    }
    job_pid() {
        status=$(launchctl print "$domain/$server_label" 2>/dev/null) || return 1
        printf '%s\n' "$status" | awk '/^[[:space:]]*pid = [1-9][0-9]*$/ { print $NF; exit }'
    }
    healthy_pid() {
        pid=$(job_pid) || return 1
        if [ -z "$fixture" ] && [ -f "$base/github-v2.json" ]; then
            read -r server_pid worker_pid wrapper_pid < "$base/github-service" || return 1
            [ "$pid" = "$wrapper_pid" ] || return 1
            pid=$server_pid
        fi
        [ -n "$pid" ] && lsof -nP -a -p "$pid" -iTCP@127.0.0.1:"$port" -sTCP:LISTEN -t
    }
    wait_healthy() {
        tries=0
        until healthy_pid >/dev/null; do
            [ "$tries" -lt 30 ] || return 1
            sleep 1
            tries=$((tries + 1))
        done
    }

    server_arguments() {
        plutil -insert ProgramArguments -json '["/bin/sh", "", ""]' "$file" &&
            plutil -replace ProgramArguments.1 -string "$app/Contents/Resources/start-v2.sh" "$file" &&
            plutil -replace ProgramArguments.2 -string "$base" "$file"
    }
    write_server_unit() {
        file=$1
        plutil -create xml1 "$file" &&
            plutil -insert Label -string "$server_label" "$file" &&
            plutil -insert FuzukueInstaller -string one-line "$file" &&
            server_arguments &&
            plutil -insert WorkingDirectory -string "$project" "$file" &&
            plutil -insert EnvironmentVariables -json '{}' "$file" &&
            plutil -insert EnvironmentVariables.HOME -string "$HOME" "$file" &&
            plutil -insert EnvironmentVariables.PATH -string "$app/Contents/Resources/bin:$cli_path" "$file" &&
            plutil -insert RunAtLoad -bool YES "$file" &&
            plutil -insert KeepAlive -json '{"SuccessfulExit":false}' "$file" &&
            plutil -insert ExitTimeOut -integer 75 "$file" &&
            plutil -insert Umask -integer 63 "$file" &&
            plutil -insert StandardOutPath -string "$logs/desktop-server.log" "$file" &&
            plutil -insert StandardErrorPath -string "$logs/desktop-server.err.log" "$file" &&
            plutil -lint -s "$file"
    }
    cli_path_for() {
        # Store only absolute entries. Preserve paths such as nvm and Volta for the GUI session.
        path="$1:$HOME/.local/bin:$HOME/bin:$HOME/.npm-global/bin:$HOME/.volta/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
        cli_path=
        while [ -n "$path" ]; do
            dir=${path%%:*}
            case $path in *:*) path=${path#*:} ;; *) path= ;; esac
            case $dir in
                /*) case ":$cli_path:" in *":$dir:"*) ;; *) cli_path="${cli_path:+$cli_path:}$dir" ;; esac ;;
            esac
        done
    }
    probe_cli() {
        backend=$1
        shift
        (
            PATH="${bundle:-$app}/Contents/Resources/bin:$cli_path"
            export PATH
            command "$backend" "$@" </dev/null >/dev/null 2>&1 &
            probe=$!
            (sleep 8; kill "$probe") >/dev/null 2>&1 &
            timer=$!
            result=0
            wait "$probe" || result=$?
            kill "$timer" 2>/dev/null || :
            wait "$timer" 2>/dev/null || :
            exit "$result"
        )
    }

    # Retire only launch agents from our two previous installers. Never remove
    # their app, version links, state root or user configuration.
    retire_agents() {
        for old in com.fuzukue.desktop.update com.fuzukue.release-update com.fuzukue.desktop.server com.fuzukue.secretaire; do
            unit="$agents/$old.plist"
            [ -f "$unit" ] && [ ! -L "$unit" ] || continue
            [ "$(plist Label "$unit")" = "$old" ] || continue
            case $old in
                com.fuzukue.desktop.*) owned_unit "$unit" || continue ;;
                *) grep -Fq '<!-- Managed by fuzukue release installer -->' "$unit" || continue ;;
            esac
            if loaded "$old"; then
                owned_job "$old" "$unit" || continue
                stop_job "$old" || continue
                stopped_agents="$stopped_agents $old"
            fi
            retired_agents="$retired_agents $old"
        done
    }

    [ ! -L "$base" ] && [ ! -L "$app" ] && [ ! -L "$server_unit" ] || local_error
    if [ -e "$app" ] && [ "$(plist CFBundleIdentifier "$app/Contents/Info.plist")" != "$bundle_id" ]; then
        fail '同じ名前のアプリがすでにあります。ホームの「アプリケーション」でそのアプリを移動してください。' \
             'An app with that name already exists. Move it out of Applications in your home folder.'
    fi
    if [ -e "$server_unit" ] && ! owned_unit "$server_unit"; then local_error; fi
    if ! "$stage_only"; then
        launchctl print "$domain" >/dev/null 2>&1 ||
            fail 'Mac の画面にログインし、ターミナルを開いてやり直してください。' \
                 'Log in to your Mac desktop, open Terminal, and try again.'
        if loaded "$server_label" && ! owned_job "$server_label" "$server_unit"; then occupied_error; fi
    fi
    if [ "$mode" = uninstall ] && [ ! -d "$base" ]; then exit 0; fi

    work= app_stage= transaction= lock_owned=false
    rollback=false server_was_loaded=false server_started=false
    server_stopped=false app_moved=false new_app=false
    stopped_agents= retired_agents=
    backup() { if [ -e "$1" ] || [ -L "$1" ]; then cp -pP "$1" "$2"; fi; }
    restore() {
        if [ -e "$1" ] || [ -L "$1" ]; then mv -f "$1" "$2"; else rm -f "$2"; fi
    }
    cleanup() {
        recovery_failed=false
        if "$rollback"; then
            if "$server_started"; then stop_job "$server_label" || :; fi
            if "$new_app"; then rm -rf "$app" || recovery_failed=true; fi
            if "$app_moved"; then
                { [ ! -e "$app" ] && mv "$app_stage/previous.app" "$app"; } || recovery_failed=true
            fi
            restore "$transaction/old-release" "$base/release" || recovery_failed=true
            if [ -z "$fixture" ]; then
                restore "$transaction/old-github" "$base/github-v2.json" || recovery_failed=true
                restore "$transaction/old-python" "$base/github-python" || recovery_failed=true
            fi
            restore "$transaction/old-cli-path" "$base/cli-path" || recovery_failed=true
            restore "$transaction/old-server.plist" "$server_unit" || recovery_failed=true
            if "$server_stopped" && "$server_was_loaded"; then
                launchctl bootstrap "$domain" "$server_unit" >/dev/null 2>&1 || :
            fi
        fi
        for old in $stopped_agents; do
            launchctl bootstrap "$domain" "$agents/$old.plist" >/dev/null 2>&1 || :
        done
        if [ -n "$work" ]; then rm -rf "$work"; fi
        if ! "$recovery_failed"; then
            if [ -n "$app_stage" ]; then rm -rf "$app_stage"; fi
            if [ -n "$transaction" ]; then rm -rf "$transaction"; fi
        fi
        if "$lock_owned"; then rm -f "$base/install.lock"; fi
    }
    trap cleanup 0
    trap 'exit 1' HUP INT TERM

    mkdir -p "$base" || local_error
    if ! shlock -p "$$" -f "$base/install.lock" 2>/dev/null; then
        fail 'インストールか更新が進行中です。少し待ってからやり直してください。' \
             'An install or update is in progress. Wait a moment and try again.'
    fi
    lock_owned=true

    case $mode in
        uninstall)
            if ! "$stage_only"; then
                if loaded "$server_label"; then stop_job "$server_label" || local_error; fi
            fi
            rm -f "$server_unit" "$base/release" "$base/cli-path" || local_error
            rm -rf "$app" || local_error
            say 'fuzukue を削除しました。作業フォルダー、履歴、設定は残っています。' \
                'fuzukue was removed. Your project, history, and settings are still on this Mac.'
            exit 0 ;;
    esac
    if [ "$mode" = install ]; then
        say 'お使いの Mac に合う fuzukue を探しています。' 'Finding fuzukue for your Mac.'
    fi
    work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-install.XXXXXXXX") || local_error
    if [ -z "$fixture" ]; then
        v2_python=${FUZUKUE_V2_PYTHON:-}
        case "$v2_python" in /*) ;; *) fail 'FUZUKUE_V2_PYTHON に cryptography 入りの Python の絶対パスを指定してください。' 'Set FUZUKUE_V2_PYTHON to an absolute Python path with cryptography.' ;; esac
        # The release packager embeds the checker and independent public pins.
        v2_index='' v2_feed='' v2_tag=''
        [ -n "$v2_index" ] || fail '信頼済みの配布用 install.sh が必要です。' 'Use the verified release install.sh.'
        cat > "$work/github_v2.py" <<'V2PY'
# V2_CHECKER
V2PY
        identity=$("$v2_python" -I "$work/github_v2.py" mac-install "$work" "$base" "$platform" "$v2_index" "$v2_feed" "$v2_tag") || verify_error
        tag=${identity% *}
        commit=${identity#* }
        printf '%s\n' "$v2_python" > "$work/github-python" || local_error
    else
        fixture_package
    fi
    unpack
    if ! "$stage_only"; then
        if loaded "$server_label"; then
            server_was_loaded=true
            running=$(job_pid) || local_error
            [ -z "$running" ] ||
                fail '先に fuzukue で作業を終え、サーバーを停止してからインストーラーを実行してください。' \
                     'Finish work in fuzukue and stop the server before running the installer.'
        fi
        retire_agents
        if lsof -nP -iTCP:"$port" -sTCP:LISTEN -t >/dev/null; then occupied_error; fi
    fi
    [ ! -L "$project" ] && [ ! -L "$applications" ] || local_error
    mkdir -p "$project" "$applications" "$agents" "$logs" || local_error
    app_stage=$(mktemp -d "$applications/.fuzukue.XXXXXXXX") || local_error
    transaction=$(mktemp -d "$base/.transaction.XXXXXXXX") || local_error

    saved_path=
    if [ -f "$base/cli-path" ]; then IFS= read -r saved_path < "$base/cli-path" || :; fi
    cli_path_for "$incoming_path:$saved_path"
    if [ ! -e "$base/config.toml" ]; then
        if "$skip_agents" || probe_cli codex --version; then
            adapter=codex model=gpt-6.2-sol
        elif probe_cli claude --version; then
            adapter=claude model=sonnet
        else
            fail 'Codex CLI または Claude Code を導入してログイン後、再実行してください。' \
                 'Install and sign in to Codex CLI or Claude Code, then retry.'
        fi
        printf 'port = %s\n[desk]\nadapter = "%s"\n[models]\nfront = "%s"\n' \
            "$port" "$adapter" "$model" > "$transaction/config.toml" &&
            printf 'project_adapter = "%s"\nproject_model = "%s"\n' "$adapter" "$model" > "$transaction/project-model.toml" &&
            mv "$transaction/project-model.toml" "$base/project-model.toml" &&
            mv "$transaction/config.toml" "$base/config.toml" || local_error
    fi
    printf '%s\n' "$cli_path" > "$transaction/cli-path" || local_error
    printf '%s\n' "$tag" > "$transaction/release" || local_error
    mv "$bundle" "$app_stage/fuzukue.app" || local_error
    write_server_unit "$transaction/server.plist" >/dev/null 2>&1 || local_error
    backup "$base/release" "$transaction/old-release" &&
    backup "$base/cli-path" "$transaction/old-cli-path" &&
        backup "$server_unit" "$transaction/old-server.plist" || local_error
    if [ -z "$fixture" ]; then
        backup "$base/github-v2.json" "$transaction/old-github" &&
            backup "$base/github-python" "$transaction/old-python" || local_error
    fi
    # Stage both downloads before changing the running service. Roll back the pair if startup fails.
    rollback=true
    if "$server_was_loaded"; then
        stop_job "$server_label" || local_error
        server_stopped=true
    fi
    if [ -e "$app" ]; then
        mv "$app" "$app_stage/previous.app" || local_error
        app_moved=true
    fi
    mv "$app_stage/fuzukue.app" "$app" || local_error
    new_app=true
    if [ -z "$fixture" ]; then
        mv -f "$work/github-v2.json" "$base/github-v2.json" &&
            mv -f "$work/github-python" "$base/github-python" || local_error
    fi
    mv -f "$transaction/server.plist" "$server_unit" &&
        mv -f "$transaction/cli-path" "$base/cli-path" || local_error
    if ! "$stage_only"; then
        launchctl bootstrap "$domain" "$server_unit" >/dev/null 2>&1 || local_error
        server_started=true
        if ! wait_healthy; then
            fail "v2 サーバーが起動しませんでした。ログを確認してください。 $logs/desktop-server.err.log" \
                 "The v2 server failed to start. Check $logs/desktop-server.err.log"
        fi
    fi
    mv -f "$transaction/release" "$base/release" || local_error
    rollback=false
    stopped_agents=
    for old in $retired_agents; do
        rm -f "$agents/$old.plist" || :
    done
    say "fuzukue v2 を導入しました。接続先は 127.0.0.1:$port です。" \
        "Installed fuzukue v2. Connect to 127.0.0.1:$port."
    if [ -z "$fixture" ]; then
        open "$app" --args "127.0.0.1:$port" || fail "Finder から $app を開いてください。" "Open $app from Finder."
    fi
    exit 0
)

{ install_fuzukue "$@"; }
