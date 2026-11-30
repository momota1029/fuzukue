#!/usr/bin/env bash
# Run from a checkout with Python 3.8+ and GNU/Linux utilities.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-install-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/Test Home"
export XDG_DATA_HOME="$tmp/xdg"
export FUZUKUE_CHANNEL=beta FUZUKUE_VERSION=v0.0.0-dogfood.1
unset FUZUKUE_SERVICE FUZUKUE_SELF_UPDATE_READY FUZUKUE_SELF_UPDATE_SOURCE
server="$root/scripts/install-server.sh"
client="$root/scripts/install-client.sh"
project="$HOME/Project & Notes"
assets="$tmp/dist"
mkdir -p "$HOME" "$project" "$assets" "$tmp/payload"
for binary in secretaire fuzukue; do
    printf '#!/bin/sh\nexit 0\n' > "$tmp/payload/$binary"
    for platform in macos-aarch64 macos-x86_64; do
        tar -czf "$assets/$binary-$FUZUKUE_VERSION-$platform.tar.gz" -C "$tmp/payload" "$binary"
    done
done
python3 "$root/scripts/release/make-manifest.py" "$FUZUKUE_VERSION" example/fuzukue "$assets" --macos --include-intel
# Check the manifest against the protocol declared by this checkout.
python3 - "$root/crates/fuzukue-proto/src" "$assets/macos-release-manifest.json" <<'PY'
import json
import re
import sys
from pathlib import Path

constants = {}
for source in Path(sys.argv[1]).glob("*.rs"):
    constants.update(re.findall(r"^pub const (\w+): u32 = (\w+);$", source.read_text(encoding="utf-8"), re.M))

expected = constants.pop("PROTOCOL_VERSION")
while not expected.isdecimal():
    expected = constants.pop(expected)
actual = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))["protocol"]
assert actual == int(expected), (actual, expected)
PY
(cd "$assets" && sha256sum --strict --check SHA256SUMS-macos)
for platform in macos-aarch64 macos-x86_64; do
    output=$(sh "$server" --fixture "$assets" --fixture-platform "$platform" --dry-run --launchd "$project")
    [[ $output == *"Verified secretaire-$FUZUKUE_VERSION-$platform.tar.gz"* ]]
    [[ $output == *"$HOME/Library/Application Support/fuzukue/install/server/$FUZUKUE_VERSION"* ]]
    [[ $output == *"$HOME/Library/LaunchAgents/com.fuzukue.secretaire.plist for $project on 127.0.0.1:7878."* ]]
    output=$(sh "$client" --fixture "$assets" --fixture-platform "$platform" --dry-run)
    [[ $output == *"Verified fuzukue-$FUZUKUE_VERSION-$platform.tar.gz"* ]]
    [[ $output == *"$HOME/Library/Application Support/fuzukue/install/client/$FUZUKUE_VERSION"* ]]
done

reject() {
    local message=$1 output
    shift
    if output=$("$@" 2>&1); then
        echo "Unexpected success for $*" >&2
        return 1
    fi
    [[ $output == *"$message"* ]] || { printf '%s\n' "$output" >&2; return 1; }
}
reject 'require the beta channel' sh "$server" --fixture "$assets" --fixture-platform macos-aarch64 --channel stable --dry-run
reject 'require the beta channel and a prerelease tag' sh "$server" --fixture "$assets" --fixture-platform macos-aarch64 --version v0.0.0 --dry-run
reject '--fixture-platform requires' sh "$server" --fixture "$assets" --fixture-platform macos-aarch64
reject '--launchd requires a macOS server' sh "$client" --fixture "$assets" --fixture-platform macos-aarch64 --dry-run --launchd "$project"

arm="$assets/secretaire-$FUZUKUE_VERSION-macos-aarch64.tar.gz"
printf 'tamper with the archive\n' >> "$arm"
reject 'SHA-256 mismatch' sh "$server" --fixture "$assets" --fixture-platform macos-aarch64 --dry-run
tar -czf "$arm" -C "$tmp/payload" fuzukue
python3 "$root/scripts/release/make-manifest.py" "$FUZUKUE_VERSION" example/fuzukue "$assets" --macos --include-intel
reject 'Expected one regular secretaire' sh "$server" --fixture "$assets" --fixture-platform macos-aarch64 --dry-run
[[ ! -e $HOME/Library && ! -e $HOME/.local && ! -e $XDG_DATA_HOME ]]
echo 'macOS installer dry-run fixtures passed.'
tar -czf "$arm" -C "$tmp/payload" secretaire

# Check the app assets used by the one-line installer as well as the legacy tarballs.
for platform in macos-aarch64 macos-x86_64; do
    bundle="$tmp/payload/fuzukue.app/Contents"
    mkdir -p "$bundle/MacOS" "$bundle/Resources/licenses"
    cp "$tmp/payload/fuzukue" "$bundle/MacOS/fuzukue"
    cp "$root/vendor/gpui-pdf/LICENSE-HARANOAJI" "$bundle/Resources/licenses/vendor_gpui-pdf_LICENSE-HARANOAJI"
    archive="$assets/fuzukue-app-$FUZUKUE_VERSION-$platform.tar.gz"
    tar -czf "$archive" -C "$tmp/payload" fuzukue.app
    tar -xOzf "$archive" fuzukue.app/Contents/Resources/licenses/vendor_gpui-pdf_LICENSE-HARANOAJI |
        cmp - "$root/vendor/gpui-pdf/LICENSE-HARANOAJI"
done
python3 "$root/scripts/release/make-manifest.py" "$FUZUKUE_VERSION" example/fuzukue "$assets" --macos --with-app --include-intel
python3 - "$assets/macos-release-manifest.json" <<'PY'
import json
import sys

with open(sys.argv[1]) as manifest:
    apps = [item for item in json.load(manifest)["artifacts"] if item["kind"] == "macos-app"]
assert [app["platform"] for app in apps] == ["macos-aarch64", "macos-x86_64"], apps
PY
(cd "$assets" && sha256sum --strict --check SHA256SUMS-macos)
mv "$archive" "$tmp/missing-app.tar.gz"
reject 'missing or empty package' python3 "$root/scripts/release/make-manifest.py" \
    "$FUZUKUE_VERSION" example/fuzukue "$assets" --macos --with-app --include-intel

mkdir -p "$tmp/invalid-pdf-fonts"
for font in HaranoAjiMincho-Regular.otf HaranoAjiMincho-Bold.otf \
    HaranoAjiGothic-Regular.otf HaranoAjiGothic-Medium.otf HaranoAjiGothic-Bold.otf; do
    printf 'corrupt fixture\n' > "$tmp/invalid-pdf-fonts/$font"
done
reject 'FAILED' sh "$root/scripts/release/fetch-pdf-fonts.sh" --verify "$tmp/invalid-pdf-fonts"
echo 'macOS app manifests and PDF font checksum fixtures passed.'
python3 "$root/scripts/release/test-macos-update.py"
python3 "$root/scripts/release/test-one-line-update.py"

# Exercise the packaged resolver with the LaunchAgent's PATH shape and real
# Git. The wrapper is a distinct file so the guard will skip the system shim.
guard="$HOME/Applications/fuzukue.app/Contents/Resources/bin"
git_bin="$tmp/Real Git & Tools"
fixture_git=$(command -v git)
mkdir -p "$guard" "$git_bin"
install -m 755 "$root/scripts/release/macos/git" "$guard/git"
reject 'Git is unavailable on this Mac.' env PATH="$guard" "$guard/git" --version
printf '#!/bin/sh\nexec "$FIXTURE_GIT" "$@"\n' > "$git_bin/git"
chmod 755 "$git_bin/git"
(
    export PATH="$guard:$git_bin" FIXTURE_GIT="$fixture_git" GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
    unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
    git -C "$project" init --quiet --template=
    git -C "$project" -c user.name='Fixture Writer' -c user.email=fixture@example.invalid \
        commit --quiet --allow-empty -m 'Initialize fuzukue project'
    [[ $(git -C "$project" log -1 --format=%s) == 'Initialize fuzukue project' ]]
    [[ -z $(git -C "$project" status --porcelain) ]]
)
echo 'Packaged Git resolver fixtures passed.'
