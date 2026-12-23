#!/usr/bin/env bash
# Assemble on the native runner so all nested executables keep their signatures.
set -euo pipefail
export COPYFILE_DISABLE=1
arch=$(uname -m)
case $(uname -s)-$arch in Darwin-arm64|Darwin-x86_64) ;; *) exit 2 ;; esac
app="dist/Fuzukue v3.app"
bin="$app/Contents/MacOS"
data="$app/Contents/Resources"
mkdir -p "$bin" "$data"/{scripts,fonts,licenses/{yulang,fuzukue},examples/{yumark_structure,yumark_slides}}
cp fonts/{latinmodern-math,HaranoAjiMincho-Regular,HaranoAjiGothic-Medium}.otf \
    yulang/web/playground/fonts/{LatinModernMath,HaranoAji}-LICENSE.txt "$data/fonts/"
roman=(
    fonts/{lmroman10-regular,lmroman10-bold,lmroman8-regular,lmromancaps10-regular,lmroman7-regular}.otf
    yulang/web/playground/fonts/LatinModern-LICENSE.txt
)
complete=true
for file in "${roman[@]}"; do
    if [[ ! -f $file || ! -s $file ]]; then complete=false; break; fi
done
if [[ $complete == true ]]; then cp "${roman[@]}" "$data/fonts/"; fi
if [[ -f fonts/FuzukueSymbols-Regular.otf ]]; then
    [[ $complete == true ]]
    while IFS= read -r name; do
        cp "fonts/$name" "$data/fonts/"
    done < scripts/release/tex-fonts.txt
fi
if [[ -n ${FUZUKUE_RELEASE_APPS:-} ]]; then
    for key in manuscript writing research book reading; do
        mkdir -p "$data/skills/v3-$key"
        cp "$FUZUKUE_RELEASE_APPS/skills/v3-$key/SKILL.md" "$data/skills/v3-$key/"
    done
    mkdir -p "$data/licenses/fuzukue-apps"
    cp "$FUZUKUE_RELEASE_APPS"/{LICENSE-MIT,LICENSE-APACHE,NOTICE} "$data/licenses/fuzukue-apps/"
fi
cp yulang/LICENSE-{MIT,APACHE} "$data/licenses/yulang/"
cp LICENSE-{MIT,APACHE} NOTICE THIRD_PARTY_NOTICES "$data/licenses/fuzukue/"
for example in yumark_structure yumark_slides; do
    cp "yulang/examples/$example/main.yu" "$data/examples/$example/"
done
cp scripts/start-v3-linux.sh "$data/scripts/"
iconutil -c icns -o "$data/fuzukue.icns" crates/fuzukue/assets/app-icon/macos/fuzukue.iconset
info="$app/Contents/Info.plist"
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string com.fuzukue.v3 "$info"
plutil -insert CFBundleName -string 'Fuzukue v3' "$info"
plutil -insert CFBundleExecutable -string fuzukue "$info"
plutil -insert CFBundleIconFile -string fuzukue.icns "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert CFBundleInfoDictionaryVersion -string 6.0 "$info"
plutil -insert CFBundleShortVersionString -string 3.0.0 "$info"
plutil -insert CFBundleVersion -string "${GITHUB_RUN_NUMBER:-1}" "$info"
plutil -insert LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET" "$info"
plutil -insert NSHighResolutionCapable -bool YES "$info"
plutil -insert FuzukueReleaseCommit -string "$(git rev-parse HEAD)" "$info"
plutil -lint "$info"
# Keep the actual GUI as the bundle's main executable so Finder and the
# Dock always identify the same application as the command-line client.
cp target/release/fuzukue-v3-client "$bin/fuzukue"
cp target/release/{fuzukue-v3-server,yumark-app,yulang-lsp,examples/yumark_canvas} "$bin/"
for exe in "$bin"/*; do
    [[ $(lipo -archs "$exe") == "$arch" ]]
    # Signing the bundle's main executable can trigger a bundle scan.
    # Sign nested code first. Intel binaries have no linker ad hoc signature.
    if [[ $exe != "$bin/fuzukue" ]]; then
        codesign --force --sign - "$exe"
        codesign --verify --strict "$exe"
    fi
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
"$bin/fuzukue" --help
archive="dist/fuzukue-v3-macos-$arch.tar.gz"
tar -czf "$archive" -C dist 'Fuzukue v3.app'
test_dir=$(mktemp -d)
trap 'rm -rf -- "$test_dir"' EXIT
tar -xzf "$archive" -C "$test_dir"
codesign --verify --deep --strict "$test_dir/Fuzukue v3.app"
"$test_dir/Fuzukue v3.app/Contents/MacOS/fuzukue" --help
python3 -B scripts/test-v3-cards.py --app "$test_dir/Fuzukue v3.app"
python3 -B scripts/test-v3-models.py "$test_dir/Fuzukue v3.app/Contents/MacOS/fuzukue-v3-server"

# Keep the regular desktop archive and updater unchanged. The card launcher
# lives outside the signed .app and is always paired with the same server.
kit="Fuzukue Card Editor"
mkdir "$test_dir/$kit" "$test_dir/unpack"
mkdir -p dist/cards
mv "$test_dir/Fuzukue v3.app" "$test_dir/$kit/"
cp scripts/open-v3-card-copy.py scripts/diagnose-v3-migration.py "$test_dir/$kit/"
cp scripts/release/cards-ja.txt "$test_dir/$kit/使い方.txt"
cp scripts/release/cards.command "$test_dir/$kit/カードを編集.command"
cp scripts/release/migrate.command "$test_dir/$kit/TeXを移行.command"
cp scripts/release/migrate-all.command "$test_dir/$kit/TeXを一括移行.command"
chmod 755 "$test_dir/$kit/"*.command
card_archive="dist/cards/fuzukue-cards-macos-$arch.tar.gz"
tar -czf "$card_archive" -C "$test_dir" "$kit"
tar -xzf "$card_archive" -C "$test_dir/unpack"
codesign --verify --deep --strict "$test_dir/unpack/$kit/Fuzukue v3.app"
python3 -B scripts/test-v3-cards.py --kit "$test_dir/unpack/$kit"
python3 -B scripts/test-v3-diagnostics.py --kit "$test_dir/unpack/$kit"
