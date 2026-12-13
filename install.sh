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
        say '使い方：Mac の v2 は --v2、従来版は引数なしでインストール、--uninstall で削除、--no-auto-update で更新通知を停止。' \
            'Use --v2 on Mac for v2, no arguments for the classic installer, with --uninstall to remove, or with --no-auto-update to pause update notices.'
    }

    mode=install v2=false fixture= stage_only=false skip_agents=false port=7878 requested=
    progress() { if [ "$mode" = apply-package ]; then printf '%s\n' "$1" || :; fi; }
    while [ "$#" -gt 0 ]; do
        case $1 in
            --uninstall|--update|--no-auto-update|--resume-auto-update|--guide) mode=${1#--} ;;
            --v2) v2=true ;;
            --start-server) mode=start-server ;;
            --check-package) mode=check-package ;;
            --apply-package) mode=apply-package; shift; requested=${1:-}; [ -n "$requested" ] || exit 2 ;;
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
            [ "$mode" != start-server ] || exit 2
            os_version=$(sw_vers -productVersion)
            [ "${os_version%%.*}" -ge 15 ] 2>/dev/null ||
                fail 'macOS 15 以降が必要です。「システム設定」の「ソフトウェアアップデート」を開いてください。' \
                     'macOS 15 or later is required. Open Software Update in System Settings.'
            ;;
        Linux)
            [ "$(uname -m)" = x86_64 ] ||
                fail '対応する Linux は x86_64 です。' 'This installer requires Linux x86_64.'
            ;;
        *) fail '対応する OS は macOS と Linux x86_64 です。' 'This installer supports macOS and Linux x86_64.' ;;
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
            manifest_name=macos-release-manifest.json sums_name=SHA256SUMS-macos ;;
        Linux) platform=linux-x86_64 manifest_name=linux-release-manifest.json sums_name=SHA256SUMS-linux ;;
    esac

    repo=momota1029/fuzukue
    base="$HOME/Library/Application Support/fuzukue/desktop-install"
    applications="$HOME/Applications"
    app="$applications/fuzukue.app"
    agents="$HOME/Library/LaunchAgents"
    logs="$HOME/Library/Logs/fuzukue"
    project="$HOME/fuzukue-project"
    server_label=com.fuzukue.desktop.server
    update_label=com.fuzukue.desktop.update
    bundle_id=com.fuzukue.desktop
    if "$v2"; then
        [ "$os" = Darwin ] || { usage >&2; exit 2; }
        case $mode in install|uninstall) ;; *) usage >&2; exit 2 ;; esac
        bundle_id=com.fuzukue.v2
        base="$HOME/Library/Application Support/fuzukue/v2"
        app="$applications/fuzukue-v2.app"
        project="$HOME/fuzukue-v2-project"
        server_label=$bundle_id.server
        update_label=$bundle_id.update
        logs="$logs/v2"
    fi
    server_unit="$agents/$server_label.plist"
    update_unit="$agents/$update_label.plist"
    domain="gui/$uid"
    endpoint="http://127.0.0.1:$port"
    support_script="$app/Contents/Resources/install.sh"
    if [ "$os" = Linux ]; then
        base="$HOME/.local/share/fuzukue/desktop-install"
        support_script="$base/current/install.sh"
        release_file="$base/current/release"
    else
        release_file="$base/release"
    fi
    gh_bin="$base/bin"
    trial="$base/package-update-trial"
    case $mode in
        check-package|apply-package)
            [ -f "$release_file" ] && [ -f "$support_script" ] || exit 2
            if [ -e "$base/auto-update-off" ]; then progress opted-out; exit 3; fi ;;
    esac
    if [ -n "$fixture" ]; then
        fixture=$(cd "$fixture" && pwd -P) || exit 2
    else
        # Use the same system developer-tools selection as the LaunchAgent.
        unset DEVELOPER_DIR
    fi

    local_error() {
        progress setup-error
        fail '準備を完了できませんでした。同じインストールコマンドをもう一度実行してください。' \
             'Setup could not finish. Run the same install command again.'
    }
    network_error() {
        progress download-error
        fail 'ダウンロードできませんでした。インターネット接続を確認してやり直してください。' \
             'The download failed. Check your internet connection and try again.'
    }
    verify_error() {
        progress verification-error
        fail '配布ファイルを確認できませんでした。配布元の GitHub Releases ページで公開状況を確認してください。' \
             'The release files could not be verified. Check the project’s GitHub Releases page.'
    }
    occupied_error() {
        fail '別の fuzukue が動いています。そちらを終了してからもう一度実行してください。' \
             'Another fuzukue is running. Stop it and run the installer again.'
    }
    fetch() {
        curl --disable --fail --silent --location --proto '=https' --proto-redir '=https' \
            --max-redirs 10 --connect-timeout 15 --max-time 600 --output "$2" "$1" </dev/null
    }
    loopback() {
        curl --disable --noproxy '*' --fail --silent --max-time 2 "$endpoint/$1" </dev/null
    }

    # Apple’s JavaScript for Automation reads real JSON, including GitHub's null fields.
    metadata() {
        if [ "$os" = Linux ]; then linux_metadata "$@"; return; fi
        osascript -l JavaScript - "$@" "$v2" <<'JXA'
ObjC.import("Foundation");

function readJSON(path) {
    const text = $.NSString.stringWithContentsOfFileEncodingError(
        path, $.NSUTF8StringEncoding, null);
    return JSON.parse(ObjC.unwrap(text));
}

const number = "(?:0|[1-9][0-9]*)";
const identifier = "(?:" + number + "|[0-9]*[A-Za-z-][0-9A-Za-z-]*)";
const version = new RegExp("^v(" + number + ")\\.(" + number + ")\\.(" + number +
    ")(?:-(" + identifier + "(?:\\." + identifier + ")*))?$");
const commit = /^[0-9a-f]{40}$/;
const digest = /^[0-9a-f]{64}$/;
const manifestName = "macos-release-manifest.json";
const sumsName = "SHA256SUMS-macos";

function requireValue(condition) {
    if (!condition) throw Error("Invalid fuzukue release metadata");
}

function compare(a, b) {
    return a === b ? 0 : a > b ? 1 : -1;
}

function compareNumber(a, b) {
    return compare(a.length, b.length) || compare(a, b);
}

function compareVersions(a, b) {
    const left = version.exec(a), right = version.exec(b);
    for (let i = 1; i <= 3; i++) {
        const order = compareNumber(left[i], right[i]);
        if (order) return order;
    }
    if (!left[4] || !right[4]) return compare(!left[4], !right[4]);
    const x = left[4].split("."), y = right[4].split(".");
    for (let i = 0; i < Math.min(x.length, y.length); i++) {
        const xn = /^[0-9]+$/.test(x[i]), yn = /^[0-9]+$/.test(y[i]);
        const order = xn && yn ? compareNumber(x[i], y[i]) :
            xn !== yn ? compare(yn, xn) : compare(x[i], y[i]);
        if (order) return order;
    }
    return compare(x.length, y.length);
}

function packageNames(tag, platform, v2) {
    if (v2) return ["fuzukue-v2-" + tag + "-" + platform + ".tar.gz"];
    return ["secretaire-" + tag + "-" + platform + ".tar.gz",
            "fuzukue-app-" + tag + "-" + platform + ".tar.gz"];
}

function run(args) {
    const [action, path, first, second, third] = args;
    const data = readJSON(path);
    const v2 = args[args.length - 1] === "true";
    switch (action) {
    case "releases": {
        const [platform, current, previousBest] = [first, second, third];
        const installed = current && version.exec(current);
        requireValue(Array.isArray(data) && (!current || installed));
        let best = previousBest;
        for (const release of data) {
            const tag = release.tag_name;
            const match = typeof tag === "string" && version.exec(tag);
            if (!match || match[0] !== tag || release.draft !== false ||
                release.prerelease !== !!match[4]) continue;
            if (installed && !installed[4] && match[4]) continue;
            const names = packageNames(tag, platform, v2).concat([manifestName, sumsName]);
            if (!Array.isArray(release.assets) ||
                !names.every(name => release.assets.filter(asset => asset.name === name).length === 1)) continue;
            if ((!current || compareVersions(tag, current) >= 0) &&
                (!best || compareVersions(tag, best) > 0)) best = tag;
        }
        return (best || "-") + " " + data.length;
    }
    case "ref":
    case "tag": {
        if (action === "ref") requireValue(data.ref === "refs/tags/" + first);
        else requireValue(data.sha === first);
        const obj = data.object;
        requireValue(obj && commit.test(obj.sha) && ["commit", "tag"].includes(obj.type));
        return obj.type + " " + obj.sha;
    }
    case "manifest": {
        const [tag, sha, platform] = [first, second, third];
        requireValue(data.schema_version === 1 && data.version === tag.slice(1) &&
            data.commit === sha && data.channel === (version.exec(tag)[4] ? "beta" : "stable"));
        requireValue(Number.isSafeInteger(data.protocol) &&
            [data.min_client_protocol, data.min_server_protocol].every(n =>
                Number.isSafeInteger(n) && n > 0 && n <= data.protocol));
        requireValue(Array.isArray(data.artifacts));
        return packageNames(tag, platform, v2).map((name, i) => {
            const kind = v2 ? "macos-v2" : i ? "macos-app" : "server";
            const items = data.artifacts.filter(x => x.kind === kind && x.platform === platform);
            requireValue(items.length === 1);
            const item = items[0];
            requireValue(item.name === name && Number.isSafeInteger(item.size) &&
                item.size > 0 && digest.test(item.sha256));
            return item.name + " " + item.size + " " + item.sha256;
        }).join("\n");
    }
    default:
        throw Error("Unknown metadata action");
    }
}
JXA
    }
    linux_metadata() {
        python3 -I - "$@" <<'PYTHON'
import json
from pathlib import Path
import re
import shutil
import sys
import tarfile

number = r"(?:0|[1-9][0-9]*)"
identifier = rf"(?:{number}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
version = re.compile(rf"v({number})\.({number})\.({number})(?:-({identifier}(?:\.{identifier})*))?")

def require(condition):
    if not condition:
        raise ValueError("Invalid fuzukue release metadata or archive")

def numeric_key(text):
    return len(text), text

def version_key(tag):
    major, minor, patch, prerelease = version.fullmatch(tag).groups()
    identifiers = tuple(
        (0, numeric_key(item)) if item.isdigit() else (1, item)
        for item in (prerelease or "").split(".")
    )
    return (*map(numeric_key, (major, minor, patch)), prerelease is None, identifiers)

def package_names(tag, platform):
    return [f"{binary}-{tag}-{platform}.tar.gz" for binary in ("secretaire", "fuzukue")]

def unpack(directory, tag, platform):
    for name, files in zip(package_names(tag, platform), (("secretaire",), ("fuzukue", "install.sh"))):
        with tarfile.open(directory / name, "r:gz") as archive:
            members = {name: [] for name in files}
            for item in archive:
                if item.name in members:
                    members[item.name].append(item)
            for filename, matches in members.items():
                require(len(matches) == 1)
                item = matches[0]
                require(item.isfile() and item.size > 0 and (filename == "install.sh" or item.mode & 0o111))
                path = directory / filename
                with archive.extractfile(item) as source, path.open("xb") as output:
                    shutil.copyfileobj(source, output)
                path.chmod(0o700)

action, path, *args = sys.argv[1:]
if action == "unpack":
    unpack(Path(path), *args)
    sys.exit(0)

data = json.loads(Path(path).read_text(encoding="utf-8"))
if action == "releases":
    platform, current, best = args
    require(isinstance(data, list) and (not current or version.fullmatch(current)))
    for release in data:
        if not isinstance(release, dict):
            continue
        tag = release.get("tag_name")
        match = isinstance(tag, str) and version.fullmatch(tag)
        if not match or release.get("draft") is not False or release.get("prerelease") is not bool(match[4]):
            continue
        if current and version_key(current)[3] and match[4]:
            continue
        names = package_names(tag, platform) + ["linux-release-manifest.json", "SHA256SUMS-linux"]
        assets = release.get("assets")
        if not isinstance(assets, list):
            continue
        asset_names = [asset.get("name") for asset in assets if isinstance(asset, dict)]
        if not all(asset_names.count(name) == 1 for name in names):
            continue
        if (not current or version_key(tag) >= version_key(current)) and (not best or version_key(tag) > version_key(best)):
            best = tag
    print(best or "-", len(data))
elif action in ("ref", "tag"):
    expected, = args
    require(data.get("ref" if action == "ref" else "sha") == ("refs/tags/" + expected if action == "ref" else expected))
    obj = data["object"]
    require(obj["type"] in ("commit", "tag") and re.fullmatch(r"[0-9a-f]{40}", obj["sha"]))
    print(obj["type"], obj["sha"])
elif action == "manifest":
    tag, commit, platform = args
    require(type(data["schema_version"]) is int and data["schema_version"] == 1
            and data["version"] == tag[1:] and data["commit"] == commit
            and data["channel"] == ("beta" if version.fullmatch(tag)[4] else "stable"))
    protocol = data["protocol"]
    require(type(protocol) is int and 0 < protocol <= 2**53 - 1)
    for field in ("min_client_protocol", "min_server_protocol"):
        require(type(data[field]) is int and 0 < data[field] <= protocol)
    artifacts = data["artifacts"]
    require(isinstance(artifacts, list))
    for name, kind in zip(package_names(tag, platform), ("server", "linux-client")):
        items = [item for item in artifacts if item["kind"] == kind and item["platform"] == platform]
        require(len(items) == 1)
        item = items[0]
        require(item["name"] == name and type(item["size"]) is int and 0 < item["size"] <= 2**53 - 1
                and re.fullmatch(r"[0-9a-f]{64}", item["sha256"]))
        print(name, item["size"], item["sha256"])
else:
    raise ValueError("Unknown metadata action")
PYTHON
    }

    get_api() {
        if [ -n "$fixture" ]; then
            cp "$fixture/api/$2.json" "$work/api.json"
        else
            fetch "https://api.github.com/repos/$repo/$1" "$work/api.json"
        fi
    }
    select_release() {
        installed=
        if [ -f "$release_file" ]; then
            IFS= read -r installed < "$release_file" || local_error
        fi
        tag= page=1
        while [ "$page" -le 1000 ]; do
            get_api "releases?per_page=100&page=$page" "releases-$page" || network_error
            row=$(metadata releases "$work/api.json" "$platform" "$installed" "$tag" 2>/dev/null) || verify_error
            tag=${row% *}
            [ "$tag" != - ] || tag=
            [ "${row##* }" = 100 ] || break
            page=$((page + 1))
        done
        [ "$page" -le 1000 ] || verify_error
        if [ "$mode" = check-package ]; then
            if [ -n "$tag" ] && [ "$tag" != "$installed" ]; then printf '%s\n' "$tag"; fi
            exit 0
        fi
        if [ "$mode" = apply-package ]; then
            # The click authorizes the version that was shown on screen.
            if [ "$tag" != "$requested" ] || [ "$tag" = "$installed" ]; then
                progress release-changed
                exit 1
            fi
        fi
        if [ -z "$tag" ]; then
            if [ "$os" = Linux ]; then
                fail 'Linux x86_64 向けの公開版がまだありません。GitHub Releases で公開状況を確認してください。' \
                     'There is no published one-line package for Linux x86_64 yet. Check GitHub Releases.'
            fi
            if "$v2"; then
                fail "この Mac ($platform) 向けの v2 配布版が見つかりません。GitHub Releases で公開状況を確認してください。" \
                     "No eligible v2 package for $platform. Check GitHub Releases."
            fi
            fail 'この Mac 向けの公開版がまだありません。GitHub Releases でベータ版の公開を待ってください。' \
                 'There is no published package for this Mac yet. Check GitHub Releases for the beta.'
        fi

        get_api "git/ref/tags/$tag" "ref-$tag" || network_error
        object=$(metadata ref "$work/api.json" "$tag" 2>/dev/null) || verify_error
        depth=0
        while [ "${object% *}" = tag ] && [ "$depth" -lt 10 ]; do
            sha=${object#* }
            get_api "git/tags/$sha" "tag-$sha" || network_error
            object=$(metadata tag "$work/api.json" "$sha" 2>/dev/null) || verify_error
            depth=$((depth + 1))
        done
        [ "${object% *}" = commit ] || verify_error
        commit=${object#* }
    }
    get_asset() {
        if [ -n "$fixture" ]; then
            cp "$fixture/assets/$tag/$1" "$work/$1"
        else
            fetch "https://github.com/$repo/releases/download/$tag/$1" "$work/$1"
        fi
    }
    checksum() {
        if [ "$os" = Linux ]; then
            output=$(sha256sum < "$1") || return
        else
            output=$(shasum -a 256 < "$1") || return
        fi
        printf '%s\n' "${output%% *}"
    }
    verify_sum() {
        expected=$(awk -v name="$1" '$2 == name { hash = $1; count++ }
            END { if (count != 1 || length(hash) != 64 || hash ~ /[^0-9a-f]/) exit 1; print hash }' \
            "$work/$sums_name") || verify_error
        actual=$(checksum "$work/$1") || verify_error
        [ "$actual" = "$expected" ] && [ "$actual" = "${2:-$expected}" ] || verify_error
    }
    download_packages() {
        get_asset "$sums_name" && get_asset "$manifest_name" || network_error
        verify_sum "$manifest_name"
        packages=$(metadata manifest "$work/$manifest_name" "$tag" "$commit" "$platform" 2>/dev/null) ||
            verify_error
        while IFS=' ' read -r name size sha; do
            get_asset "$name" || network_error
            if [ "$os" = Linux ]; then
                actual_size=$(stat -c '%s' "$work/$name") || verify_error
            else
                actual_size=$(stat -f '%z' "$work/$name") || verify_error
            fi
            [ "$actual_size" = "$size" ] || verify_error
            verify_sum "$name" "$sha"
        done <<PACKAGES
$packages
PACKAGES
    }
    unpack() {
        if "$v2"; then
            archive="$work/fuzukue-v2-$tag-$platform.tar.gz"
        else
            archive="$work/secretaire-$tag-$platform.tar.gz"
            tar -tvzf "$archive" > "$work/entries" 2>/dev/null || verify_error
            awk '$NF == "secretaire" { if (substr($0,1,1) != "-") exit 1; n++ }
                END { if (n != 1) exit 1 }' "$work/entries" || verify_error
            tar -xzf "$archive" -C "$work" secretaire 2>/dev/null || verify_error
            [ -f "$work/secretaire" ] && [ ! -L "$work/secretaire" ] && [ -x "$work/secretaire" ] || verify_error

            archive="$work/fuzukue-app-$tag-$platform.tar.gz"
        fi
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
        if "$v2"; then
            [ "$(plist CFBundleExecutable "$bundle/Contents/Info.plist")" = fuzukue-client ] &&
                [ -s "$bundle/Contents/Resources/start-v2.sh" ] || verify_error
            for binary in fuzukue-client fuzukue-server toryo-server toryo fuzukue-git-watch; do
                exe="$bundle/Contents/MacOS/$binary"
                [ -f "$exe" ] && [ -x "$exe" ] && codesign --verify --strict "$exe" 2>/dev/null || verify_error
                if [ "$binary" != fuzukue-git-watch ]; then
                    [ "$("$exe" --build-id)" = "$commit" ] || verify_error
                fi
            done
            return 0
        fi
        [ -x "$bundle/Contents/MacOS/fuzukue" ] &&
            codesign --verify --strict "$work/secretaire" 2>/dev/null || verify_error
        bundled_server="$bundle/Contents/MacOS/secretaire"
        if [ "$mode" = apply-package ] || [ -e "$bundled_server" ]; then
            [ -x "$bundled_server" ] && cmp -s "$work/secretaire" "$bundled_server" &&
                codesign --verify --strict "$bundled_server" 2>/dev/null || verify_error
        fi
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
        if "$v2"; then
            if [ -z "$fixture" ] && [ -f "$base/github-v2.json" ]; then
                read -r server_pid worker_pid wrapper_pid < "$base/github-service" || return 1
                [ "$pid" = "$wrapper_pid" ] || return 1
                pid=$server_pid
            fi
            [ -n "$pid" ] && lsof -nP -a -p "$pid" -iTCP@127.0.0.1:"$port" -sTCP:LISTEN -t
            return
        fi
        [ -n "$pid" ] && [ "$(loopback self-update/health)" = "$pid" ] && printf '%s\n' "$pid"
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
        if "$v2"; then
            plutil -insert ProgramArguments -json '["/bin/sh", "", ""]' "$file" &&
                plutil -replace ProgramArguments.1 -string "$app/Contents/Resources/start-v2.sh" "$file" &&
                plutil -replace ProgramArguments.2 -string "$base" "$file"
        else
            plutil -insert ProgramArguments -json '["", ""]' "$file" &&
                plutil -replace ProgramArguments.0 -string "$base/secretaire" "$file" &&
                plutil -replace ProgramArguments.1 -string "$project" "$file"
        fi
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
            { "$v2" || {
                plutil -insert EnvironmentVariables.FUZUKUE_ADDR -string "127.0.0.1:$port" "$file" &&
                plutil -insert EnvironmentVariables.FUZUKUE_MACOS_PACKAGE -string 1 "$file" &&
                plutil -insert EnvironmentVariables.FUZUKUE_MACOS_PACKAGE_TRIAL -string "$trial" "$file"
            }; } &&
            plutil -insert RunAtLoad -bool YES "$file" &&
            plutil -insert KeepAlive -json '{"SuccessfulExit":false}' "$file" &&
            plutil -insert ExitTimeOut -integer 75 "$file" &&
            plutil -insert Umask -integer 63 "$file" &&
            plutil -insert StandardOutPath -string "$logs/desktop-server.log" "$file" &&
            plutil -insert StandardErrorPath -string "$logs/desktop-server.err.log" "$file" &&
            plutil -lint -s "$file"
    }
    write_update_unit() {
        file=$1
        plutil -create xml1 "$file" &&
            plutil -insert Label -string "$update_label" "$file" &&
            plutil -insert FuzukueInstaller -string one-line "$file" &&
            plutil -insert ProgramArguments -json '["/bin/sh", "", "--update"]' "$file" &&
            plutil -replace ProgramArguments.1 -string "$support_script" "$file" &&
            plutil -insert EnvironmentVariables -json '{}' "$file" &&
            plutil -insert EnvironmentVariables.HOME -string "$HOME" "$file" &&
            plutil -insert ProcessType -string Background "$file" &&
            plutil -insert StartInterval -integer 21600 "$file" &&
            plutil -insert Umask -integer 63 "$file" &&
            plutil -insert StandardOutPath -string "$logs/desktop-update.log" "$file" &&
            plutil -insert StandardErrorPath -string "$logs/desktop-update.err.log" "$file" &&
            plutil -lint -s "$file"
    }

    package_health() {
        pid=$(job_pid) || return 1
        [ -n "$pid" ] || return 1
        actual=$(curl --disable --noproxy '*' --fail --silent --max-time 2 \
            --dump-header "$work/health-headers" "$endpoint/self-update/health" </dev/null) || return 1
        [ "$actual" = "$pid" ] && awk -v commit="$1" '
            tolower($1) == "x-fuzukue-build-id:" { sub(/\r$/, "", $2); if ($2 == commit) found = 1 }
            END { exit !found }' "$work/health-headers"
    }

    wait_package_health() {
        for attempt in $(seq 30); do
            if package_health "$1"; then return 0; fi
            sleep 1
        done
        return 1
    }

    swap_package() {
        "$1/Contents/MacOS/fuzukue" --package-swap "$app" "$app_stage/fuzukue.app"
    }

    package_cleanup() {
        recovery_failed=false
        if "$package_switching" && [ "$(plist FuzukueReleaseTag "$app/Contents/Info.plist")" = "$tag" ]; then
            package_swapped=true
        fi
        # Removing the marker commits the transaction and opens admission.
        # Even an exit signal at that point must leave the new service running.
        if "$package_swapped" && [ ! -e "$trial" ]; then return; fi
        if [ -n "$client_pid" ]; then
            kill -KILL "$client_pid" 2>/dev/null || :
            wait "$client_pid" 2>/dev/null || :
        fi
        if "$package_swapped"; then
            progress rolling-back
            if loaded "$server_label" && ! stop_job "$server_label"; then
                recovery_failed=true
            fi
            if ! "$recovery_failed"; then
                swap_package "$app_stage/fuzukue.app" &&
                    mv -f "$transaction/old-release" "$base/release" || recovery_failed=true
            fi
        fi
        if ! "$recovery_failed"; then
            rm -f "$trial" || recovery_failed=true
        fi
        if "$package_swapped" && ! "$recovery_failed"; then
            launchctl bootstrap "$domain" "$server_unit" >/dev/null 2>&1 &&
                wait_package_health "$old_commit" || recovery_failed=true
            if ! "$recovery_failed"; then progress rolled-back; fi
        elif "$package_reserved" && ! "$recovery_failed" && [ -z "$(job_pid)" ]; then
            launchctl kickstart "$domain/$server_label" >/dev/null 2>&1 &&
                wait_package_health "$old_commit" || recovery_failed=true
        fi
        if "$recovery_failed"; then progress rollback-error; fi
    }

    apply_package() {
        if "$stage_only" || ! owned_job "$server_label" "$server_unit" ||
            [ ! -L "$base/secretaire" ] ||
            [ "$(readlink "$base/secretaire")" != "$app/Contents/MacOS/secretaire" ] ||
            [ "$(plist EnvironmentVariables.FUZUKUE_MACOS_PACKAGE_TRIAL "$server_unit")" != "$trial" ] ||
            [ -e "$trial" ]; then
            local_error
        fi
        old_commit=$(plist FuzukueReleaseCommit "$app/Contents/Info.plist") || local_error
        app_stage=$(mktemp -d "$applications/.fuzukue.XXXXXXXX") || local_error
        transaction=$(mktemp -d "$base/.transaction.XXXXXXXX") || local_error
        mv "$bundle" "$app_stage/fuzukue.app" &&
            cp -p "$base/release" "$transaction/old-release" &&
            printf '%s\n' "$tag" > "$transaction/release" || local_error

        # The UI checks unsaved edits and freezes input here, after verification.
        progress staged
        IFS= read -r consent && [ "$consent" = apply ] || exit 1
        if [ -e "$base/auto-update-off" ]; then progress opted-out; exit 3; fi
        pid=$(healthy_pid) || { progress server-stop-error; exit 1; }
        package_health "$old_commit" || { progress server-stop-error; exit 1; }
        token=$(uuidgen) || local_error
        package_active=true
        (set -C; printf '%s\n' "$token" > "$trial") || local_error
        progress reserving
        package_reserved=true
        code=$(printf '{"pid":%s,"token":"%s"}' "$pid" "$token" |
            curl --disable --noproxy '*' --silent --max-time 20 \
                --output /dev/null --write-out '%{http_code}' \
                --header 'Content-Type: application/json' --data-binary @- \
                "$endpoint/self-update/package-shutdown") ||
            { progress server-stop-error; exit 1; }
        if [ "$code" = 409 ]; then progress busy; exit 1; fi
        [ "$code" = 204 ] || { progress server-stop-error; exit 1; }
        for attempt in $(seq 20); do
            running=$(job_pid) || { progress server-stop-error; exit 1; }
            if [ -z "$running" ]; then break; fi
            sleep 1
        done
        # Never signal the old service. Its verified process must exit itself.
        [ -z "$running" ] && ! loopback self-update/health >/dev/null ||
            { progress server-stop-error; exit 1; }

        progress starting-server
        package_switching=true
        swap_package "$app" || local_error
        package_swapped=true
        launchctl kickstart "$domain/$server_label" >/dev/null 2>&1 &&
            wait_package_health "$commit" || { progress server-start-error; exit 1; }

        progress starting-app
        "$app/Contents/MacOS/fuzukue" --package-trial "$work" "$commit" \
            </dev/null >> "$logs/desktop-update-app.log" 2>&1 &
        client_pid=$!
        ready=
        for attempt in $(seq 30); do
            kill -0 "$client_pid" 2>/dev/null || break
            if [ -f "$work/app-ready" ] &&
                [ "$(awk 'NR == 1 { print }' "$work/app-ready")" = "$client_pid $commit" ]; then
                ready=true
                break
            fi
            sleep 1
        done
        [ -n "$ready" ] && kill -0 "$client_pid" 2>/dev/null ||
            { progress app-start-error; exit 1; }
        package_health "$commit" || { progress server-start-error; exit 1; }
        mv -f "$transaction/release" "$base/release" || local_error
        # The candidate server has accepted only health probes so far.
        rm -f "$trial" || local_error
        package_active=false
        progress complete
        exit 0
    }

    cli_path_for() {
        # Store only absolute entries. Preserve paths such as nvm and Volta for the GUI session.
        path="$1:$HOME/.local/bin:$HOME/bin:$HOME/.npm-global/bin:$HOME/.volta/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
        cli_path=
        if [ -x "$gh_bin/gh" ]; then cli_path=$gh_bin; fi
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
    login_hint() {
        if probe_cli claude auth status || probe_cli codex login status; then return 1; fi
        if (PATH=$cli_path command -v claude >/dev/null); then
            say '会話を始めるには、ターミナルで次の行を実行して自分のアカウントでログインしてください。' \
                'To start a conversation, run this line in Terminal and sign in to your account.'
            printf '%s\n' 'PATH="$HOME/.local/bin:$PATH" claude auth login'
        elif (PATH=$cli_path command -v codex >/dev/null); then
            say '会話を始めるには、ターミナルで次の行を実行して自分のアカウントでログインしてください。' \
                'To start a conversation, run this line in Terminal and sign in to your account.'
            printf '%s\n' 'PATH="$HOME/.local/bin:$PATH" codex login'
        else
            say '会話を始めるには、インストールコマンドをもう一度実行し、Claude Code か Codex を選んでください。' \
                'To start a conversation, run the install command again and choose Claude Code or Codex.'
        fi
    }
    ask() {
        answer=
        ( : </dev/tty ) 2>/dev/null || return 1
        say "$@" >/dev/tty && IFS= read -r answer </dev/tty
    }
    yes_answer() { case $answer in y|Y|yes|Yes|YES) return 0 ;; *) return 1 ;; esac; }

    git_hint() {
        (PATH=$cli_path "$app/Contents/Resources/bin/git" --version >/dev/null 2>&1) && return 1
        say '変更履歴と取り消しには Git が必要です。ターミナルでインストールコマンドをもう一度実行してください。' \
            'Change history and undo require Git. Run the install command again in Terminal.'
    }
    require_git() {
        git_guard="$bundle/Contents/Resources/bin/git"
        (PATH=$cli_path "$git_guard" --version >/dev/null 2>&1) && return 0
        if ask '原稿の変更履歴を残すには Git が必要です。Apple のコマンドラインツールを入れますか？ macOS の画面が開き、インストールにしばらくかかります。［y: 開く / Enter: 終了］' \
            'Git protects your manuscript history. Install Apple’s command line tools? A macOS dialog will open, and installation may take a while. [y: open / Enter: exit]' &&
            yes_answer; then
            if xcode-select --install </dev/null; then
                fail 'macOS の画面で「インストール」を選んでください。導入が終わったら、ターミナルで同じ fuzukue のインストールコマンドをもう一度実行してください。' \
                     'Choose Install in the macOS dialog. When it finishes, run the same fuzukue install command again in Terminal.'
            fi
            fail 'Apple のインストール画面を開けませんでした。実行中の導入があれば完了を待ち、同じコマンドをもう一度実行してください。' \
                 'The Apple installer could not be opened. If installation is already running, let it finish and run the same command again.'
        fi
        fail 'Git が必要です。Mac の「ターミナル」で同じインストールコマンドを実行し、Apple のツールの導入を選んでください。' \
             'Git is required. Run the same install command in the Mac Terminal and choose to install Apple’s tools.'
    }
    setup_project_git() (
        PATH="$bundle/Contents/Resources/bin:$cli_path"
        export PATH
        # Ignore Git context inherited from the folder where the installer was invoked.
        git_env_keys=$(git rev-parse --local-env-vars) || local_error
        for git_env_key in $git_env_keys; do unset "$git_env_key"; done
        unset GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM GIT_CONFIG_NOSYSTEM
        unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL EMAIL
        cd "$project" || local_error
        if [ ! -e .git ] && [ ! -L .git ]; then
            git init --quiet --template= || local_error
        fi
        # Compare physical paths on macOS, including when HOME is reached via a symlink.
        repo_root=$(git rev-parse --show-toplevel) || local_error
        [ "$(cd "$repo_root" && pwd -P)" = "$(pwd -P)" ] || local_error
        if [ -z "$(git config --get user.name)" ]; then
            ask '履歴に表示する名前を入力してください。ニックネームでもかまいません。' \
                'Enter the name to show in Git history. A nickname is fine.' || answer=
            case $answer in
                *[![:space:]]*) git config --local --replace-all -- user.name "$answer" || local_error ;;
                *) fail '履歴に表示する名前が必要です。ターミナルで同じインストールコマンドをもう一度実行してください。' \
                        'Git needs a display name. Run the same install command again in Terminal.' ;;
            esac
        fi
        if [ -z "$(git config --get user.email)" ]; then
            git config --local --replace-all user.email fuzukue@users.noreply.invalid || local_error
        fi
        if ! git rev-parse --verify HEAD >/dev/null 2>&1; then
            # Establish a baseline without sweeping up existing files or staged work.
            git -c core.hooksPath=/dev/null -c commit.gpgsign=false commit --quiet \
                --only --allow-empty -m 'Initialize fuzukue project' </dev/null || local_error
            git rev-parse --verify HEAD >/dev/null || local_error
        fi
    )

    gh_version_of() {
        gh_version_output=$(GH_NO_UPDATE_NOTIFIER=1 "$1" --version </dev/null 2>/dev/null) || return 1
        printf '%s\n' "$gh_version_output" | awk '
            NR == 1 && $1 == "gh" && $2 == "version" && $3 ~ /^[0-9]+[.][0-9]+[.][0-9]+$/ { print $3; found=1 }
            END { exit !found }'
    }
    require_gh() {
        # Update the version and both SHA-256 digests together from cli/cli's release.
        gh_version=2.105.0
        case $platform in
            macos-aarch64) gh_arch=arm64; gh_sha=2a5d03103ae444927383b93d9ffd65579a26e2eb900ce1cf11f55258d5319ded ;;
            macos-x86_64) gh_arch=amd64; gh_sha=23602cbccbbdc6285a8520745b714cb927ce2ca621779373c2a20cd8e33fda66 ;;
        esac
        gh_command=$(PATH=$cli_path command -v gh) || gh_command=
        gh_installed=
        if [ -n "$gh_command" ]; then gh_installed=$(gh_version_of "$gh_command") || gh_installed=; fi
        if [ -n "$gh_installed" ]; then
            [ "$gh_command" = "$gh_bin/gh" ] || return 0
            if awk -v have="$gh_installed" -v want="$gh_version" 'BEGIN {
                split(have, h, "."); split(want, w, ".")
                for (i = 1; i <= 3; i++) if (h[i]+0 != w[i]+0) exit !(h[i]+0 > w[i]+0)
            }'; then return 0; fi
            ask "GitHub CLI を公式版 $gh_version に更新しますか？［y: 更新 / Enter: あとで］" \
                "Update GitHub CLI to official version $gh_version? [y: update / Enter: later]" &&
                yes_answer || return 0
        else
            if ! ask "GitHub に要望や変更を送るための GitHub CLI（gh）を入れますか？ 公式版 $gh_version をホームに入れます。［y: インストール / Enter: 終了］" \
                "Install GitHub CLI (gh) so you can send requests and proposed changes to GitHub? Official version $gh_version will be installed in your home folder. [y: install / Enter: exit]" ||
                ! yes_answer; then
                fail 'GitHub CLI（gh）が必要です。ターミナルで同じインストールコマンドを実行し、導入を選んでください。' \
                     'GitHub CLI (gh) is required. Run the same install command in Terminal and choose to install it.'
            fi
        fi
        gh_package="gh_${gh_version}_macOS_$gh_arch"
        if [ -n "$fixture" ]; then
            cp "$fixture/gh/$gh_package.zip" "$work/gh.zip" &&
                IFS= read -r gh_sha < "$fixture/gh/$gh_package.sha256" || network_error
        else
            fetch "https://github.com/cli/cli/releases/download/v$gh_version/$gh_package.zip" "$work/gh.zip" || network_error
        fi
        if [ "$(checksum "$work/gh.zip")" != "$gh_sha" ] ||
            ! unzip -p "$work/gh.zip" "$gh_package/bin/gh" > "$transaction/gh" ||
            ! chmod 755 "$transaction/gh" ||
            [ "$(gh_version_of "$transaction/gh")" != "$gh_version" ]; then
            fail 'GitHub CLI の配布ファイルを確認できませんでした。同じインストールコマンドをもう一度実行してください。' \
                 'The GitHub CLI download could not be verified. Run the same install command again.'
        fi
        [ ! -L "$gh_bin" ] && [ ! -d "$gh_bin/gh" ] &&
            mkdir -p "$gh_bin" && mv -f "$transaction/gh" "$gh_bin/gh" || local_error
        cli_path_for "$cli_path"
    }
    gh_hint() {
        gh_command=$(PATH=$cli_path command -v gh) || {
            say 'GitHub CLI（gh）が見つかりません。ターミナルで fuzukue のインストールコマンドをもう一度実行してください。' \
                'GitHub CLI (gh) is missing. Run the fuzukue install command again in Terminal.'
            return 0
        }
        (unset GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN GH_CONFIG_DIR
         export GH_PROMPT_DISABLED=1
         probe_cli gh auth status --hostname github.com) && return 1
        say '原稿を読んだり書いたりするだけなら、GitHub へのログインはあとでかまいません。要望やプルリクエストを送るときは、ターミナルで次の行を実行し、表示されたコードを使ってブラウザで自分の GitHub アカウントにログインしてください。' \
            'You can read and write locally before signing in to GitHub. To send requests or pull requests, run this line in Terminal and use the displayed code to sign in with your own GitHub account in the browser.'
        if [ "$gh_command" = "$gh_bin/gh" ]; then
            printf '%s\n' '"$HOME/Library/Application Support/fuzukue/desktop-install/bin/gh" auth login --hostname github.com --git-protocol https --web'
        else
            # The resolved tool may be outside the login shell's PATH.
            quoted_gh=$(printf '%s\n' "$gh_command" | sed "s/'/'\\\\''/g")
            printf "'%s' auth login --hostname github.com --git-protocol https --web\n" "$quoted_gh"
        fi
    }

    require_cli() {
        "$skip_agents" && return 0
        if probe_cli claude --version || probe_cli codex --version; then return 0; fi
        if ask '会話に使う公式ツールを選んでください。［1: Claude Code / 2: Codex / Enter: 終了］' \
            'Choose an official tool for conversations. [1: Claude Code / 2: Codex / Enter: exit]'; then
            case $answer in
                1) url=https://claude.ai/install.sh; shell=/bin/bash; provider=claude ;;
                2) url=https://chatgpt.com/codex/install.sh; shell=/bin/sh; provider=codex ;;
                *) provider= ;;
            esac
            if [ -n "$provider" ] &&
                { if [ -n "$fixture" ]; then cp "$fixture/$provider.sh" "$work/provider.sh"; else fetch "$url" "$work/provider.sh"; fi; } &&
                (PATH="$bundle/Contents/Resources/bin:$cli_path" "$shell" "$work/provider.sh" </dev/tty) &&
                probe_cli "$provider" --version; then
                return 0
            fi
        fi
        fail '会話には Claude Code か Codex が必要です。ターミナルで同じインストールコマンドをもう一度実行してください。' \
             'Claude Code or Codex is required for conversations. Run the same install command again in Terminal.'
    }

    linux_slot() {
        link="$base/$1"
        if [ ! -L "$link" ]; then [ ! -e "$link" ]; return; fi
        ref=$(readlink "$link") || return 1
        case $ref in versions/release.*/*) return 1 ;; versions/release.*) ;; *) return 1 ;; esac
        [ -d "$base/$ref" ] && [ ! -L "$base/$ref" ] || return 1
        printf '%s\n' "$ref"
    }

    linux_peer() {
        case $1 in ''|0|*[!0-9]*) return 1 ;; esac
        [ "/proc/$1/exe" -ef "$2" ]
    }

    linux_health() {
        [ -f "$1/server.pid" ] && IFS= read -r expected_pid < "$1/server.pid" || return 1
        health_pid=$(curl --disable --noproxy '*' --fail --silent --max-time 2 \
            --dump-header "$work/health-headers" "$endpoint/self-update/health" </dev/null) || return 1
        [ "$health_pid" = "$expected_pid" ] && linux_peer "$health_pid" "$1/secretaire" &&
            awk -v commit="$(cat "$1/commit")" '
                tolower($1) == "x-fuzukue-build-id:" { sub(/\r$/, "", $2); if ($2 == commit) found = 1 }
                END { exit !found }' "$work/health-headers"
    }

    linux_start() {
        if linux_health "$1"; then return 0; fi
        if loopback self-update/health >/dev/null; then return 1; fi
        [ ! -L "$project" ] && mkdir -p "$project" || return 1
        if [ ! -f "$1/server.pid" ] || ! IFS= read -r server_pid < "$1/server.pid" ||
            ! linux_peer "$server_pid" "$1/secretaire"; then
            exec 8>"$1/server-start.lock"
            flock 8 || { exec 8>&-; return 1; }
            (
                cd "$project" || exit 1
                unset FUZUKUE_SERVICE FUZUKUE_SELF_UPDATE_READY FUZUKUE_SELF_UPDATE_SOURCE
                export PATH="$cli_path" FUZUKUE_ADDR="127.0.0.1:$port" FUZUKUE_LINUX_PACKAGE_TRIAL="$trial"
                # The child records its PID while holding both locks. The
                # kernel releases its descriptors only when the binary starts.
                exec nohup /usr/bin/python3 -I -c '
import os
from pathlib import Path
import sys
directory, executable, project = sys.argv[1:]
(Path(directory) / "server.pid").write_text(str(os.getpid()) + "\n")
for fd in (8, 9):
    os.set_inheritable(fd, False)
os.execv(executable, [executable, project])
                ' "$1" "$1/secretaire" "$project"
            ) </dev/null >> "$base/server.log" 2>&1 &
            server_pid=$!
            exec 8>&-
        fi
        for attempt in $(seq 30); do
            if linux_health "$1"; then return 0; fi
            kill -0 "$server_pid" 2>/dev/null || return 1
            sleep 1
        done
        return 1
    }

    linux_reserve_stop() {
        linux_health "$1" || { progress server-stop-error; return 1; }
        old_pid=$health_pid
        token=$(cat /proc/sys/kernel/random/uuid) || return 1
        (set -C; printf '%s\n' "$token" > "$trial") || return 1
        stop_requested=true
        progress reserving
        code=$(printf '{"pid":%s,"token":"%s"}' "$old_pid" "$token" |
            curl --disable --noproxy '*' --silent --max-time 20 \
                --output /dev/null --write-out '%{http_code}' \
                --header 'Content-Type: application/json' --data-binary @- \
                "$endpoint/self-update/package-shutdown") ||
            { progress server-stop-error; return 1; }
        if [ "$code" = 409 ]; then
            progress busy
            say '作業が進行中です。作業を終えてからもう一度実行してください。' \
                'Work is active. Finish it before trying again.' >&2
            return 1
        fi
        [ "$code" = 204 ] || { progress server-stop-error; return 1; }
        for attempt in $(seq 20); do
            if ! linux_peer "$old_pid" "$1/secretaire"; then
                if ! loopback self-update/health >/dev/null; then return 0; fi
                break
            fi
            sleep 1
        done
        progress server-stop-error
        return 1
    }

    linux_stop_trial_server() {
        # If interrupted during fork/exec, wait until the process has taken
        # on the recorded executable before deciding whether to signal it.
        if [ -f "$1/server-start.lock" ]; then
            flock -w 5 "$1/server-start.lock" true || return 1
        fi
        if [ ! -f "$1/server.pid" ]; then return 0; fi
        IFS= read -r trial_pid < "$1/server.pid" || return 1
        if linux_peer "$trial_pid" "$1/secretaire"; then
            kill -KILL "$trial_pid" 2>/dev/null || :
            for attempt in $(seq 20); do
                if ! linux_peer "$trial_pid" "$1/secretaire"; then return 0; fi
                sleep 0.1
            done
            return 1
        fi
    }

    linux_recover() {
        pending_ref=$(linux_slot pending) || return 1
        if [ -n "$pending_ref" ] && [ "$pending_ref" != "$current_ref" ]; then
            # Only the trial process can be terminated this way. It has never
            # admitted work. The installed server has to shut itself down.
            linux_stop_trial_server "$base/$pending_ref" || return 1
        fi
        rm -f "$trial" "$base/pending" || return 1
        if [ -n "$pending_ref" ] && [ "$pending_ref" != "$current_ref" ]; then
            rm -rf "$base/$pending_ref" || return 1
        fi
    }

    linux_cleanup() {
        exec 8>&-
        if [ -n "$candidate" ] || "$stop_requested"; then
            live_ref=$(linux_slot current) || live_ref=
            if [ -n "$candidate" ] && [ "$live_ref" = "$candidate_ref" ]; then
                if rm -f "$trial" "$base/pending"; then
                    if [ -n "$current_ref" ]; then rm -rf "$base/$current_ref"; fi
                else
                    progress rollback-error
                fi
            else
                if [ -n "$linux_client_pid" ] && linux_peer "$linux_client_pid" "$candidate/fuzukue"; then
                    kill -KILL "$linux_client_pid" 2>/dev/null || :
                    wait "$linux_client_pid" 2>/dev/null || :
                fi
                if "$trial_started"; then progress rolling-back; fi
                if linux_recover; then
                    if [ -n "$candidate" ]; then rm -rf "$candidate"; fi
                    if "$stop_requested" && [ -n "$current_ref" ] &&
                        ! linux_peer "$old_pid" "$base/$current_ref/secretaire"; then
                        if linux_start "$base/$current_ref"; then
                            if "$trial_started"; then progress rolled-back; fi
                        else
                            progress rollback-error
                        fi
                    fi
                else
                    progress rollback-error
                fi
            fi
        fi
        if [ -n "$work" ]; then rm -rf "$work"; fi
    }

    linux_stage() {
        linux_metadata unpack "$work" "$tag" "$platform" 2>/dev/null || verify_error
        candidate=$(mktemp -d "$base/versions/release.XXXXXXXX") || local_error
        candidate_ref="versions/${candidate##*/}"
        cp "$work/secretaire" "$work/fuzukue" "$work/install.sh" "$candidate" &&
            printf '%s\n' "$tag" > "$candidate/release" &&
            printf '%s\n' "$commit" > "$candidate/commit" &&
            ln -s "$candidate_ref" "$candidate/.current" || local_error
    }

    linux_apply() {
        "$stage_only" && local_error
        progress staged
        IFS= read -r consent && [ "$consent" = apply ] || exit 1
        if [ -e "$base/auto-update-off" ]; then progress opted-out; exit 3; fi
        ln -s "$candidate_ref" "$base/pending" || local_error
        linux_reserve_stop "$base/$current_ref" || exit 1
        trial_started=true
        progress starting-server
        linux_start "$candidate" || { progress server-start-error; exit 1; }

        progress starting-app
        nohup "$candidate/fuzukue" --package-trial "$work" "$commit" \
            9>&- </dev/null >> "$base/update-app.log" 2>&1 &
        linux_client_pid=$!
        ready=false
        for attempt in $(seq 30); do
            kill -0 "$linux_client_pid" 2>/dev/null || break
            if [ -f "$work/app-ready" ] &&
                [ "$(awk 'NR == 1 { print }' "$work/app-ready")" = "$linux_client_pid $commit" ]; then
                ready=true
                break
            fi
            sleep 1
        done
        "$ready" && linux_peer "$linux_client_pid" "$candidate/fuzukue" ||
            { progress app-start-error; exit 1; }
        linux_health "$candidate" || { progress server-start-error; exit 1; }

        # The link switches the client, server, helper and release marker together.
        mv -Tf "$candidate/.current" "$base/current" || local_error
        rm -f "$trial" || local_error
        progress complete
    }

    linux_link() {
        destination="$HOME/.local/bin/$1"
        target="$base/current/$1"
        if [ -L "$destination" ] && [ "$(readlink "$destination")" = "$target" ]; then return 0; fi
        ln -sT "$target" "$destination" ||
            fail "$destination はすでに存在します。" "$destination already exists."
    }

    linux_install() {
        case $mode in update|guide) exit 0 ;; esac
        [ ! -L "$base" ] && [ ! -L "$base/versions" ] || local_error
        if [ "$mode" = uninstall ] && [ ! -d "$base" ]; then exit 0; fi
        if [ "$mode" = check-package ]; then
            work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-check.XXXXXXXX") || local_error
            trap 'rm -rf "$work"' 0
            select_release
        fi

        current_ref= candidate= candidate_ref= linux_client_pid= work= old_pid=
        stop_requested=false trial_started=false
        trap linux_cleanup 0
        trap 'exit 1' HUP INT TERM
        if [ "$mode" = apply-package ]; then trap '' PIPE; fi
        mkdir -p "$base/versions" || local_error
        [ "$(stat -c '%u' "$base")" = "$uid" ] && [ ! -L "$base/install.lock" ] || local_error
        exec 9>>"$base/install.lock"
        if ! flock -n 9; then
            progress busy
            fail 'インストールか更新が進行中です。少し待ってからやり直してください。' \
                 'An install or update is in progress. Wait a moment and try again.'
        fi
        current_ref=$(linux_slot current) || local_error
        linux_recover || local_error
        cli_path_for "$incoming_path"
        case $mode in
            no-auto-update|resume-auto-update)
                [ -n "$current_ref" ] || local_error
                if [ "$mode" = no-auto-update ]; then
                    touch "$base/auto-update-off" || local_error
                    say '更新通知を停止しました。' 'Update notices are paused.'
                else
                    rm -f "$base/auto-update-off" || local_error
                    say '新しい版の通知を再開しました。更新はアプリから実行できます。' \
                        'Update notices are enabled. You can apply an update in the app.'
                fi
                exit 0 ;;
        esac

        work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-install.XXXXXXXX") || local_error
        case $mode in
            start-server)
                [ -n "$current_ref" ] && linux_start "$base/$current_ref"
                exit $? ;;
            uninstall)
                if [ -n "$current_ref" ] && linux_health "$base/$current_ref"; then
                    linux_reserve_stop "$base/$current_ref" || exit 1
                fi
                rm -f "$base/current" || local_error
                stop_requested=false
                rm -f "$trial" "$base/auto-update-off" || local_error
                for binary in fuzukue secretaire; do
                    path="$HOME/.local/bin/$binary"
                    if [ -L "$path" ] && [ "$(readlink "$path")" = "$base/current/$binary" ]; then
                        rm -f "$path" || local_error
                    fi
                done
                if [ -n "$current_ref" ]; then rm -rf "$base/$current_ref" || local_error; fi
                say 'fuzukue を削除しました。作業フォルダー、履歴、設定は残っています。' \
                    'fuzukue was removed. Your project, history, and settings are still on this machine.'
                exit 0 ;;
        esac

        progress checking
        select_release
        if [ "$mode" = apply-package ] || [ "$tag" != "$installed" ]; then
            progress downloading
            download_packages
            progress verifying
            linux_stage
            if [ "$mode" = apply-package ]; then linux_apply; exit $?; fi
            if ! "$stage_only" && loopback self-update/health >/dev/null; then
                if [ -n "$current_ref" ] && linux_health "$base/$current_ref"; then
                    fail '新しい版は実行中の fuzukue アプリから適用してください。' \
                         'Apply the new release from the running fuzukue app.'
                fi
                occupied_error
            fi
        fi

        mkdir -p "$HOME/.local/bin" || local_error
        for binary in fuzukue secretaire; do
            path="$HOME/.local/bin/$binary"
            if { [ -e "$path" ] || [ -L "$path" ]; } &&
                { [ ! -L "$path" ] || [ "$(readlink "$path")" != "$base/current/$binary" ]; }; then
                fail "$path はすでに存在します。" "$path already exists."
            fi
        done
        if [ -n "$candidate" ] && [ -z "$current_ref" ]; then
            "$candidate/fuzukue" --configure-external >/dev/null 2>&1 || local_error
        fi
        linux_link fuzukue
        linux_link secretaire
        if [ -n "$candidate" ]; then
            mv -Tf "$candidate/.current" "$base/current" || local_error
        fi
        say 'fuzukue をインストールしました。ターミナルから次のコマンドで開けます。' \
            'fuzukue is installed. Open it from a terminal with this command.'
        printf '%s\n' '"$HOME/.local/bin/fuzukue"'
        if [ -z "$fixture" ] && [ -z "$current_ref" ] &&
            { [ -n "${DISPLAY:-}" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; }; then
            nohup "$base/current/fuzukue" 9>&- </dev/null >> "$base/app.log" 2>&1 &
        fi
        exit 0
    }

    if [ "$os" = Linux ]; then linux_install; fi

    if [ "$mode" = guide ]; then
        saved_path=
        if [ -f "$base/cli-path" ]; then IFS= read -r saved_path < "$base/cli-path" || :; fi
        cli_path_for "$saved_path"
        message=
        for hint in login_hint git_hint gh_hint; do
            if guidance=$("$hint"); then
                if [ -n "$message" ]; then
                    message=$(printf '%s\n\n%s' "$message" "$guidance")
                else
                    message=$guidance
                fi
            fi
        done
        [ -n "$message" ] || exit 0
        if "$stage_only"; then printf '%s\n' "$message"; exit 0; fi
        osascript - "$message" >/dev/null <<'APPLESCRIPT'
on run argv
    display dialog (item 1 of argv) with title "fuzukue" buttons {"OK"} default button "OK" giving up after 300
end run
APPLESCRIPT
        exit $?
    fi

    [ ! -L "$base" ] && [ ! -L "$app" ] && [ ! -L "$server_unit" ] && [ ! -L "$update_unit" ] || local_error
    if [ -e "$app" ] && [ "$(plist CFBundleIdentifier "$app/Contents/Info.plist")" != "$bundle_id" ] &&
        { "$v2" || [ ! -f "$base/release" ] || [ ! -f "$support_script" ]; }; then
        fail '同じ名前のアプリがすでにあります。ホームの「アプリケーション」でそのアプリを移動してください。' \
             'An app with that name already exists. Move it out of Applications in your home folder.'
    fi
    for unit in "$server_unit" "$update_unit"; do
        if [ -e "$unit" ] && ! owned_unit "$unit"; then local_error; fi
    done
    if ! "$stage_only"; then
        launchctl print "$domain" >/dev/null 2>&1 ||
            fail 'Mac の画面にログインし、ターミナルを開いてやり直してください。' \
                 'Log in to your Mac desktop, open Terminal, and try again.'
        for label in "$server_label" "$update_label"; do
            if loaded "$label" && ! owned_job "$label" "$agents/$label.plist"; then occupied_error; fi
        done
    fi
    # Scheduled package replacement needs a server-side admission reservation.
    if [ "$mode" = update ]; then exit 0; fi
    if [ "$mode" = check-package ]; then
        work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-check.XXXXXXXX") || local_error
        trap 'rm -rf "$work"' 0
        select_release
    fi
    if [ "$mode" = uninstall ] && [ ! -d "$base" ]; then exit 0; fi

    work= app_stage= transaction= lock_owned=false
    rollback=false server_was_loaded=false server_started=false update_started=false
    server_stopped=false app_moved=false new_app=false
    package_active=false package_switching=false package_swapped=false package_reserved=false client_pid=
    backup() { if [ -e "$1" ] || [ -L "$1" ]; then cp -pP "$1" "$2"; fi; }
    restore() {
        if [ -e "$1" ] || [ -L "$1" ]; then mv -f "$1" "$2"; else rm -f "$2"; fi
    }
    cleanup() {
        recovery_failed=false
        if "$package_active"; then package_cleanup; fi
        if "$rollback"; then
            if "$update_started"; then stop_job "$update_label" || :; fi
            if "$server_started"; then stop_job "$server_label" || :; fi
            if "$new_app"; then rm -rf "$app" || recovery_failed=true; fi
            if "$app_moved"; then
                { [ ! -e "$app" ] && mv "$app_stage/previous.app" "$app"; } || recovery_failed=true
            fi
            if ! "$v2"; then
                restore "$transaction/old-secretaire" "$base/secretaire" || recovery_failed=true
                restore "$transaction/old-update.plist" "$update_unit" || recovery_failed=true
            fi
            restore "$transaction/old-release" "$base/release" || recovery_failed=true
            if "$v2" && [ -z "$fixture" ]; then
                restore "$transaction/old-github" "$base/github-v2.json" || recovery_failed=true
                restore "$transaction/old-python" "$base/github-python" || recovery_failed=true
            fi
            restore "$transaction/old-cli-path" "$base/cli-path" || recovery_failed=true
            restore "$transaction/old-server.plist" "$server_unit" || recovery_failed=true
            if "$server_stopped" && "$server_was_loaded"; then
                launchctl bootstrap "$domain" "$server_unit" >/dev/null 2>&1 || :
            fi
        fi
        if [ -n "$work" ]; then rm -rf "$work"; fi
        if ! "$recovery_failed"; then
            if [ -n "$app_stage" ]; then rm -rf "$app_stage"; fi
            if [ -n "$transaction" ]; then rm -rf "$transaction"; fi
        fi
        if "$lock_owned"; then rm -f "$base/install.lock"; fi
    }
    trap cleanup 0
    trap 'exit 1' HUP INT TERM
    # Once consent arrives, losing the progress reader must not stop the transaction.
    if [ "$mode" = apply-package ]; then trap '' PIPE; fi

    mkdir -p "$base" || local_error
    if ! shlock -p "$$" -f "$base/install.lock" 2>/dev/null; then
        fail 'インストールか更新が進行中です。少し待ってからやり直してください。' \
             'An install or update is in progress. Wait a moment and try again.'
    fi
    lock_owned=true

    case $mode in
        uninstall)
            if ! "$stage_only"; then
                for label in "$update_label" "$server_label"; do
                    if loaded "$label"; then stop_job "$label" || local_error; fi
                done
            fi
            rm -f "$server_unit" "$update_unit" "$base/secretaire" "$base/release" "$base/cli-path" "$base/auto-update-off" ||
                local_error
            rm -rf "$app" || local_error
            say 'fuzukue を削除しました。作業フォルダー、履歴、設定は残っています。' \
                'fuzukue was removed. Your project, history, and settings are still on this Mac.'
            exit 0 ;;
        no-auto-update|resume-auto-update)
            [ -f "$base/release" ] || local_error
            if [ "$mode" = no-auto-update ]; then
                touch "$base/auto-update-off" || local_error
                say '更新通知を停止しました。' 'Update notices are paused.'
            else
                rm -f "$base/auto-update-off" || local_error
                say '新しい版の通知を再開しました。更新はアプリから実行できます。' \
                    'Update notices are enabled. You can apply an update in the app.'
            fi
            exit 0 ;;
    esac
    if [ "$mode" = install ]; then
        say 'お使いの Mac に合う fuzukue を探しています。' 'Finding fuzukue for your Mac.'
    fi
    work=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-install.XXXXXXXX") || local_error
    progress checking
    if "$v2" && [ -z "$fixture" ]; then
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
        select_release
        progress downloading
        download_packages
    fi
    progress verifying
    unpack
    if [ "$mode" = apply-package ]; then apply_package; fi

    if ! "$stage_only"; then
        if loaded "$server_label"; then
            server_was_loaded=true
            running=$(job_pid) || local_error
            [ -z "$running" ] ||
                fail '先に fuzukue で作業を終え、サーバーを停止してからインストーラーを実行してください。' \
                     'Finish work in fuzukue and stop the server before running the installer.'
        elif "$v2"; then
            if lsof -nP -iTCP:"$port" -sTCP:LISTEN -t >/dev/null; then occupied_error; fi
        elif loopback self-update/health >/dev/null; then
            occupied_error
        fi
    fi
    [ ! -L "$project" ] && [ ! -L "$applications" ] || local_error
    mkdir -p "$project" "$applications" "$agents" "$logs" || local_error
    app_stage=$(mktemp -d "$applications/.fuzukue.XXXXXXXX") || local_error
    transaction=$(mktemp -d "$base/.transaction.XXXXXXXX") || local_error

    saved_path=
    if [ -f "$base/cli-path" ]; then IFS= read -r saved_path < "$base/cli-path" || :; fi
    if [ "$mode" = install ]; then
        cli_path_for "$incoming_path:$saved_path"
        if "$v2"; then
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
        else
            require_git
            require_gh
            require_cli
            setup_project_git || exit 1
        fi
    else
        cli_path_for "$saved_path"
    fi
    printf '%s\n' "$cli_path" > "$transaction/cli-path" || local_error
    printf '%s\n' "$tag" > "$transaction/release" || local_error
    if "$v2"; then
        : # All v2 executables move together in the bundle.
    elif [ -x "$bundled_server" ]; then
        ln -s "$app/Contents/MacOS/secretaire" "$transaction/secretaire" || local_error
    else
        mv "$work/secretaire" "$transaction/secretaire" || local_error
    fi
    mv "$bundle" "$app_stage/fuzukue.app" || local_error
    write_server_unit "$transaction/server.plist" >/dev/null 2>&1 || local_error
    "$v2" || write_update_unit "$transaction/update.plist" >/dev/null 2>&1 || local_error
    backup "$base/secretaire" "$transaction/old-secretaire" &&
        backup "$base/release" "$transaction/old-release" &&
        backup "$base/cli-path" "$transaction/old-cli-path" &&
        backup "$server_unit" "$transaction/old-server.plist" &&
        backup "$update_unit" "$transaction/old-update.plist" || local_error

    if "$v2" && [ -z "$fixture" ]; then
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
    if "$v2" && [ -z "$fixture" ]; then
        mv -f "$work/github-v2.json" "$base/github-v2.json" &&
            mv -f "$work/github-python" "$base/github-python" || local_error
    fi
    { "$v2" || mv -f "$transaction/secretaire" "$base/secretaire"; } &&
        mv -f "$transaction/server.plist" "$server_unit" &&
        mv -f "$transaction/cli-path" "$base/cli-path" || local_error
    if ! "$stage_only"; then
        launchctl bootstrap "$domain" "$server_unit" >/dev/null 2>&1 || local_error
        server_started=true
        if ! wait_healthy; then
            if "$v2"; then
                fail "v2 サーバーが起動しませんでした。ログを確認してください。 $logs/desktop-server.err.log" \
                     "The v2 server failed to start. Check $logs/desktop-server.err.log"
            fi
            fail 'fuzukue を起動できませんでした。Mac を再起動してから、同じインストールコマンドをもう一度実行してください。' \
                 'fuzukue could not start. Restart your Mac and run the same install command again.'
        fi
    fi
    "$v2" || mv -f "$transaction/update.plist" "$update_unit" || local_error
    if ! "$v2" && ! "$stage_only" && ! loaded "$update_label"; then
        launchctl bootstrap "$domain" "$update_unit" >/dev/null 2>&1 || local_error
        update_started=true
    fi
    mv -f "$transaction/release" "$base/release" || local_error
    if ! "$v2" && [ "$mode" = install ] && [ ! -f "$transaction/old-release" ]; then
        "$app/Contents/MacOS/fuzukue" --configure-external >/dev/null 2>&1 ||
            fail 'アプリの接続設定を保存できませんでした。fuzukue を閉じてから、もう一度実行してください。' \
                 'The app’s connection settings could not be saved. Quit fuzukue and try again.'
    fi
    rollback=false

    if "$v2"; then
        say "fuzukue v2 を導入しました。接続先は 127.0.0.1:$port です。" \
            "Installed fuzukue v2. Connect to 127.0.0.1:$port."
        if [ -z "$fixture" ]; then
            open "$app" --args "127.0.0.1:$port" || fail "Finder から $app を開いてください。" "Open $app from Finder."
        fi
        exit 0
    fi
    if [ "$mode" = install ]; then
        bundle=$app
        say 'インストールできました。ホームの「アプリケーション」にある fuzukue を開けます。' \
            'fuzukue is installed. Open it from Applications in your home folder.'
        say '開発元の警告で開けない場合は、配布元を確かめてから「システム設定」→「プライバシーとセキュリティ」を確認してください。' \
            'If macOS blocks the app, verify its source, then check System Settings > Privacy & Security.'
        if ! "$skip_agents"; then login_hint || :; fi
        gh_hint || :
        if [ -z "$fixture" ]; then
            open "$app" >/dev/null 2>&1 ||
                say 'Finder の「アプリケーション」から fuzukue を開いてください。' \
                    'Open fuzukue from Applications in your home folder using Finder.'
        fi
    else
        say "fuzukue を $tag に更新しました。" "fuzukue was updated to $tag."
    fi
)

{ install_fuzukue "$@"; }
