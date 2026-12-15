#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ! $1 =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "Usage: $0 <release-tag> <output-dir>" >&2
    exit 2
fi
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) platform=macos-aarch64 ;;
    Darwin-x86_64) platform=macos-x86_64 ;;
    *) echo 'A native macOS runner is required.' >&2; exit 2 ;;
esac

tag=$1
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
commit=$(git -C "$root" rev-parse --verify 'HEAD^{commit}')
export FUZUKUE_SERVER_BUILD_ID=$commit FUZUKUE_CLIENT_BUILD_ID=$commit
export COPYFILE_DISABLE=1
export MACOSX_DEPLOYMENT_TARGET=15.0
mkdir -p -- "$2"
out=$(cd -- "$2" && pwd -P)
stage=$(mktemp -d "${TMPDIR:-/tmp}/fuzukue-package.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

sh "$root/scripts/release/fetch-pdf-fonts.sh" "$stage/pdf-fonts"
notices=(LICENSE-APACHE LICENSE-MIT NOTICE THIRD_PARTY_NOTICES)
client_notices=(
    vendor/gpui-base/LICENSE-APACHE vendor/gpui-pre/LICENSE-APACHE vendor/gpui-pdf/LICENSE
    vendor/gpui-pdf/LICENSE-HAYRO-MIT vendor/gpui-pdf/LICENSE-ADOBE-CMAPS
    vendor/gpui-pdf/LICENSE-HARANOAJI
    vendor/sudare/LICENSE-APACHE vendor/sudare/LICENSE-MIT
    vendor/sudare/LICENSES/fuzukue-MIT.txt vendor/sudare/LICENSES/KaTeX-OFL-1.1.txt
    vendor/sudare/LICENSES/RaTeX-MIT.txt vendor/sudare/THIRD_PARTY_NOTICES.md
    crates/fuzukue/assets/icons/LICENSE crates/fuzukue/assets/icons/LICENSE-FEATHER
)
app="$stage/fuzukue.app"
contents="$app/Contents"
resources="$contents/Resources"
mkdir -p "$contents/MacOS" "$resources/bin" "$resources/licenses"
cp "$root/install.sh" "$resources/install.sh"
install -m 755 "$root/scripts/release/macos/git" "$resources/bin/git"
for notice in "${notices[@]}" "${client_notices[@]}"; do
    cp "$root/$notice" "$resources/licenses/${notice//\//_}"
done

info="$contents/Info.plist"
version=${tag#v}
version=${version%%-*}
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string com.fuzukue.v2 "$info"
plutil -insert CFBundleName -string fuzukue-v2 "$info"
plutil -insert CFBundleDisplayName -string 'fuzukue v2' "$info"
plutil -insert CFBundleExecutable -string fuzukue-client "$info"
plutil -insert CFBundleIconFile -string fuzukue.icns "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert CFBundleInfoDictionaryVersion -string 6.0 "$info"
plutil -insert CFBundleShortVersionString -string "$version" "$info"
plutil -insert CFBundleVersion -string "$version" "$info"
plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$info"
plutil -insert NSHighResolutionCapable -bool YES "$info"
plutil -insert FuzukueReleaseTag -string "$tag" "$info"
plutil -insert FuzukueReleaseCommit -string "$commit" "$info"
plutil -lint "$info"
iconutil -c icns -o "$resources/fuzukue.icns" "$root/crates/fuzukue/assets/app-icon/macos/fuzukue.iconset"

cargo build --locked --release --manifest-path "$root/Cargo.toml" --target-dir "$stage/target" \
    -p fuzukue-server -p fuzukue-git-watch -p toryo-core \
    --bin fuzukue-server --bin fuzukue-git-watch --bin toryo --bin toryo-server
FUZUKUE_PDF_FONT_DIR="$stage/pdf-fonts" FUZUKUE_MANUSCRIPT_FONT_DIR="$stage/pdf-fonts" \
    cargo build --locked --release --manifest-path "$root/crates/fuzukue/Cargo.toml" \
    --target-dir "$stage/target" --features fuzukue-client --bin fuzukue-client
cp "$root/scripts/release/activate_v2.py" "$root/scripts/release/github_v2.py" "$root/scripts/release/macos/start-v2.sh" "$resources/"
for binary in fuzukue-client fuzukue-server fuzukue-git-watch toryo toryo-server; do
    exe="$contents/MacOS/$binary"
    cp "$stage/target/release/$binary" "$exe"
    [[ $(lipo -archs "$exe") == "$(uname -m)" ]]
    codesign --force --sign - "$exe"
    codesign --verify --strict "$exe"
    if [[ $binary != fuzukue-git-watch ]]; then
        [[ $("$exe" --build-id) == "$commit" ]]
    fi
done
codesign --force --sign - "$app"
codesign --verify --strict "$app"
bash "$root/scripts/release/check-research-harness.sh" "$contents/MacOS/fuzukue-server" "$stage/research-harness"
archive="fuzukue-v2-$tag-$platform.tar.gz"
python3 "$root/scripts/release/package_v2.py" bundle "$app" "$stage/$archive"
mv -f -- "$stage/$archive" "$out/$archive"
