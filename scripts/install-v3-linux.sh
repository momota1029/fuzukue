#!/usr/bin/env bash
# Run as "bash Install.sh" from the unpacked Linux/WSL bundle.
set -euo pipefail
umask 077
unset CDPATH

fail() { printf '%s\n' "$*" >&2; exit 1; }
exists() { [[ -e $1 || -L $1 ]]; }
if (( $# )); then
    echo '使い方  bash Install.sh'
    [[ $1 == --help || $1 == -h ]] && exit 0
    exit 2
fi
[[ ${HOME:-} == /* && $HOME != / ]] || fail 'ホームディレクトリを確認してください。'
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'この配布物は Linux x86-64 または WSL 用です。'

data=$(cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")/data" && pwd)
bin="$HOME/.local/bin"
command_path="$bin/fuzukue"
base="$HOME/.local/lib/fuzukue-v3"
launcher=scripts/start-v3-linux.sh
marker=fuzukue-v3-linux-install-1
base_files=(
    linux/{fuzukue-v3-server,fuzukue-v3-client,yumark_canvas,yumark-app}
    "$launcher"
    fonts/{latinmodern-math,HaranoAjiMincho-Regular,HaranoAjiGothic-Medium}.otf
    fonts/{LatinModernMath,HaranoAji}-LICENSE.txt
    examples/{yumark_structure,yumark_slides}/main.yu
    licenses/yulang/{LICENSE-MIT,LICENSE-APACHE}
    licenses/fuzukue/{LICENSE-MIT,LICENSE-APACHE,NOTICE,THIRD_PARTY_NOTICES}
)
skill_files=(
    skills/v3-{manuscript,writing,research,book,reading}/SKILL.md
    licenses/fuzukue-apps/{LICENSE-MIT,LICENSE-APACHE,NOTICE}
)
roman_files=(
    fonts/{lmroman10-regular,lmroman10-bold,lmroman8-regular,lmromancaps10-regular,lmroman7-regular}.otf
    fonts/LatinModern-LICENSE.txt
)
tex_files=(
    fonts/lmroman12-regular.otf
    fonts/lmroman9-regular.otf
    fonts/lmroman12-bold.otf
    fonts/lmroman17-regular.otf
    fonts/lmsans8-regular.otf
    fonts/lmsans9-regular.otf
    fonts/lmsans10-bold.otf
    fonts/lmsans10-regular.otf
    fonts/lmsans12-regular.otf
    fonts/lmsans17-regular.otf
    fonts/HaranoAjiGothic-Bold.otf
    fonts/HaranoAjiGothic-Regular.otf
    fonts/texgyreheros-regular.otf
    fonts/texgyreheros-bold.otf
    fonts/texgyreheros-italic.otf
    fonts/texgyreheros-bolditalic.otf
    fonts/TeXGyre-LICENSE.txt
    fonts/ipaexm.ttf
    fonts/ipaexg.ttf
    fonts/IPAex-LICENSE.txt
    fonts/LiberationSans-Regular.ttf
    fonts/LiberationSans-Bold.ttf
    fonts/LiberationSans-Italic.ttf
    fonts/LiberationSans-BoldItalic.ttf
    fonts/Liberation-LICENSE.txt
    fonts/FuzukueSymbols-Regular.otf
    fonts/FuzukueSymbols-OFL.txt
    fonts/STIXTwoMath-Regular.otf
    fonts/STIX-LICENSE.txt
)
italic_files=(fonts/lmroman{7,8,9,10,12}-italic.otf)
mono_files=(fonts/lmmono{8,9,10,12}-regular.otf)
oblique_files=(fonts/lmsans{8,9,10,12,17}-oblique.otf)
termes_files=(fonts/texgyretermes-{regular,italic}.otf)
tiny_files=(fonts/lmroman5-regular.otf)
footnote_files=(fonts/lmroman6-regular.otf)
small_bold_files=(fonts/lmroman{8,9}-bold.otf)
script_bold_files=(fonts/lmroman7-bold.otf)
includes_any_font() {
    local dir=$1 file
    shift
    for file in "$@"; do
        if exists "$dir/$file"; then return 0; fi
    done
    return 1
}
# Determine the manifest separately for the incoming bundle and each
# installed version. Keep the digest order of the three-font releases.
has_roman() {
    local file
    for file in "${roman_files[@]}"; do
        [[ -f "$1/$file" && ! -L "$1/$file" && -s "$1/$file" ]] || return 1
    done
}
files=("${base_files[@]}" linux/yulang-lsp)
if has_roman "$data"; then files+=("${roman_files[@]}"); fi
if exists "$data/fonts/FuzukueSymbols-Regular.otf"; then
    has_roman "$data" || fail 'Latin Modern の書体一式がありません。'
    files+=("${tex_files[@]}")
fi
if includes_any_font "$data" "${italic_files[@]}"; then
    exists "$data/fonts/FuzukueSymbols-Regular.otf" || fail 'TeX 用の書体一式がありません。'
    files+=("${italic_files[@]}")
fi
if includes_any_font "$data" "${mono_files[@]}"; then
    includes_any_font "$data" "${italic_files[@]}" || fail 'TeX 用の斜体がありません。'
    files+=("${mono_files[@]}")
fi
if includes_any_font "$data" "${oblique_files[@]}"; then
    includes_any_font "$data" "${mono_files[@]}" || fail 'TeX 用の等幅書体がありません。'
    files+=("${oblique_files[@]}")
fi
if includes_any_font "$data" "${termes_files[@]}"; then
    exists "$data/fonts/TeXGyre-LICENSE.txt" || fail 'TeX Gyre のライセンスがありません。'
    files+=("${termes_files[@]}")
fi
if includes_any_font "$data" "${tiny_files[@]}"; then
    includes_any_font "$data" "${termes_files[@]}" || fail 'TeX Gyre Termes の書体がありません。'
    files+=("${tiny_files[@]}")
fi
if includes_any_font "$data" "${footnote_files[@]}"; then
    includes_any_font "$data" "${tiny_files[@]}" || fail 'Latin Modern Roman 5 の書体がありません。'
    files+=("${footnote_files[@]}")
fi
if includes_any_font "$data" "${small_bold_files[@]}"; then
    includes_any_font "$data" "${footnote_files[@]}" || fail 'Latin Modern Roman 6 の書体がありません。'
    files+=("${small_bold_files[@]}")
fi
if includes_any_font "$data" "${script_bold_files[@]}"; then
    includes_any_font "$data" "${small_bold_files[@]}" || fail 'Latin Modern Roman Bold 8・9 の書体がありません。'
    files+=("${script_bold_files[@]}")
fi
if exists "$data/skills"; then files+=("${skill_files[@]}"); fi
for file in "${files[@]}"; do
    [[ -f "$data/$file" && ! -L "$data/$file" && -s "$data/$file" ]] ||
        fail "配布ファイルを確認してください。data/$file"
done

# Recognize only our own managed symlink and unmodified payload. The digest
# identifies local contents; it is not authentication of a downloaded archive.
digest() (
    cd -- "$1"
    sha256sum -- "${files[@]}" | sha256sum | cut -d' ' -f1
)
managed() {
    local dir=$1
    # Preview 1 did not ship an LSP. Verify its original manifest and digest.
    local -a files=("${base_files[@]}")
    if exists "$dir/linux/yulang-lsp"; then files+=(linux/yulang-lsp); fi
    if has_roman "$dir"; then files+=("${roman_files[@]}"); fi
    if exists "$dir/fonts/FuzukueSymbols-Regular.otf"; then
        has_roman "$dir" || return 1
        files+=("${tex_files[@]}")
    fi
    if includes_any_font "$dir" "${italic_files[@]}"; then
        exists "$dir/fonts/FuzukueSymbols-Regular.otf" || return 1
        files+=("${italic_files[@]}")
    fi
    if includes_any_font "$dir" "${mono_files[@]}"; then
        includes_any_font "$dir" "${italic_files[@]}" || return 1
        files+=("${mono_files[@]}")
    fi
    if includes_any_font "$dir" "${oblique_files[@]}"; then
        includes_any_font "$dir" "${mono_files[@]}" || return 1
        files+=("${oblique_files[@]}")
    fi
    if includes_any_font "$dir" "${termes_files[@]}"; then
        exists "$dir/fonts/TeXGyre-LICENSE.txt" || return 1
        files+=("${termes_files[@]}")
    fi
    if includes_any_font "$dir" "${tiny_files[@]}"; then
        includes_any_font "$dir" "${termes_files[@]}" || return 1
        files+=("${tiny_files[@]}")
    fi
    if includes_any_font "$dir" "${footnote_files[@]}"; then
        includes_any_font "$dir" "${tiny_files[@]}" || return 1
        files+=("${footnote_files[@]}")
    fi
    if includes_any_font "$dir" "${small_bold_files[@]}"; then
        includes_any_font "$dir" "${footnote_files[@]}" || return 1
        files+=("${small_bold_files[@]}")
    fi
    if includes_any_font "$dir" "${script_bold_files[@]}"; then
        includes_any_font "$dir" "${small_bold_files[@]}" || return 1
        files+=("${script_bold_files[@]}")
    fi
    if exists "$dir/skills"; then files+=("${skill_files[@]}"); fi
    [[ -d $dir && ! -L $dir && -O $dir && ${dir%/*} == "$base" &&
       ${dir##*/} =~ ^[0-9a-f]{64}$ && -x "$dir/$launcher" ]] || return 1
    [[ -z $(find "$dir" ! -type d ! -type f -print -quit) ]] || return 1
    [[ $(find "$dir" -type f -printf . | wc -c) == "${#files[@]}" ]] || return 1
    [[ $(digest "$dir") == "${dir##*/}" ]]
}
prior=$(type -P fuzukue || true)
if [[ -n $prior && $prior != "$command_path" && ! $prior -ef $command_path ]]; then
    fail "別の fuzukue が PATH にあります。先にそのコマンドの場所を確認してください。$prior"
fi
if exists "$base"; then
    [[ -d $base && ! -L $base && -O $base &&
       -f "$base/.managed" && ! -L "$base/.managed" &&
       $(<"$base/.managed") == "$marker" ]] ||
        fail "管理外のインストール先には書き込みません。$base"
else
    ! exists "$command_path" || fail "既存のコマンドを移動するか名前を変更してください。$command_path"
    mkdir -p -- "$HOME/.local/lib"
    mkdir -- "$base"
    printf '%s\n' "$marker" >"$base/.managed"
fi
exec 9<"$base"
flock -n 9 || fail '別のインストールが進行中です。'
old=
if exists "$command_path"; then
    old=$(readlink -- "$command_path" || true)
    [[ $old == */"$launcher" ]] && managed "${old%/"$launcher"}" ||
        fail "管理外または変更済みの fuzukue を上書きしません。$command_path"
fi

# Keep the previous version usable while a running client still needs it.
# A manual install can run alongside the desktop. Only the post-exit
# updater knows its previous desktop has closed.
mkdir -p -- "$bin"
stage=$(mktemp -d "$base/.stage.XXXXXXXXXX")
linkdir=
cleanup() {
    [[ -z $stage ]] || rm -rf -- "$stage"
    [[ -z $linkdir ]] || rm -rf -- "$linkdir"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
for file in "${files[@]}"; do
    case $file in linux/*|"$launcher") mode=700 ;; *) mode=600 ;; esac
    install -Dm "$mode" -- "$data/$file" "$stage/$file"
done
release="$base/$(digest "$stage")"
if exists "$release"; then
    managed "$release" || fail "変更済みのインストール先を確認してください。$release"
else
    mv -T -- "$stage" "$release"
    stage=
fi
if [[ -z $old ]]; then
    ln -sT -- "$release/$launcher" "$command_path"
elif [[ $old != "$release/$launcher" ]]; then
    linkdir=$(mktemp -d "$bin/.fuzukue.XXXXXXXXXX")
    ln -s -- "$release/$launcher" "$linkdir/fuzukue"
    [[ $(readlink -- "$command_path") == "$old" ]] || fail 'インストール中に起動コマンドが変わりました。'
    mv -T -- "$linkdir/fuzukue" "$command_path"
fi

# Prune only the exact old payload verified by the desktop and installer.
# Standalone servers and other sessions can still be using it.
if [[ -n $old && $old != "$release/$launcher" && -n ${FUZUKUE_VERIFIED_ARCHIVE:-} ]]; then
    previous=${old%/"$launcher"}
    if [[ ${FUZUKUE_CURRENT:-} == "$previous/linux/fuzukue-v3-client" ]] &&
       managed "$previous" && [[ -d /proc/self ]] &&
       [[ -z $(find /proc/[0-9]*/exe -lname "$previous/linux/*" -print -quit 2>/dev/null) ]]; then
        rm -r -- "$previous" || echo '前の版を残しました。' >&2
    fi
fi

# WSLg and desktop environments discover per-user launchers here.
menu="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
shortcut="$menu/fuzukue-v3.desktop"
if ! exists "$shortcut"; then
    if [[ $menu == /* && $command_path != *[[:cntrl:]]* ]] && mkdir -p -- "$menu"; then
        # Quote the desktop entry's Exec argument, including field codes.
        escaped=$(printf '%s' "$command_path" | sed 's/[\\"$\x60]/\\&/g;s/\\/\\\\/g;s/%/%%/g')
        if (set -C; printf '%s\n' '[Desktop Entry]' 'Type=Application' 'Name=Fuzukue v3' \
                "Exec=\"$escaped\"" 'Icon=accessories-text-editor' 'Terminal=false' \
                'Categories=Office;WordProcessor;' >"$shortcut"); then
            printf 'ショートカット  %s\n' "$shortcut"
        fi
    fi
fi

printf 'インストール先  %s\n' "$command_path"
if [[ :$PATH: == *":$bin:"* ]]; then
    echo '起動  fuzukue'
else
    echo '起動  "$HOME/.local/bin/fuzukue"'
    echo 'fuzukue だけで起動するには ~/.local/bin を PATH に追加してください。'
    echo '今のシェルでの設定例  export PATH="$HOME/.local/bin:$PATH"'
fi
echo 'Windows 版で［Windows + WSL］を選ぶと両方の原稿を開けます。同じ保存先・チャットモードなら、WSL から直接開いた画面とサーバーを共有できます。'
