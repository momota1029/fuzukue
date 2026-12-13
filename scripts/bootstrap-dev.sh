#!/bin/sh
# Standalone entry point. Keep stdin available for the installer and gh.
set -eu
canonical=momota1029/fuzukue
base=https://github.com
die() { printf '%s\n' "$*" >&2; exit 1; }
ask() {
    printf '%s' "$1" >&2
    IFS= read -r reply || die '入力を中止しました。'
}
need_gh() {
    command -v gh >/dev/null || die 'GitHub CLI (gh) をインストールしてください。'
    export GH_HOST=github.com
    if ! login=$(gh api user --jq .login); then
        ask 'github.com に gh auth login でログインしますか [y/N] '
        case $reply in y|Y|yes|YES) ;; *) die '中止しました。';; esac
        gh auth login --hostname github.com
        login=$(gh api user --jq .login)
    fi
    case $login in ''|*[!a-zA-Z0-9-]*) die 'GitHub アカウントを確認できません。';; esac
}
is_fork() {
    source_repo=$(gh api "repos/$1" --jq '(.source.full_name // .parent.full_name // "-")') ||
        die "取得失敗: $1"
    [ "$source_repo" = "$canonical" ]
}
find_fork() {
    need_gh
    [ "$login" != momota1029 ] || die '本家の所有者は 1 を選択してください。'
    # A failed lookup must never count as permission to create.
    candidates=$(gh api --paginate 'user/repos?affiliation=owner&per_page=100' \
        --jq '.[] | [.full_name,.fork] | @tsv')
    repo=
    conflict=
    while IFS="$(printf '\t')" read -r candidate forked; do
        [ -n "$candidate" ] || continue
        case $candidate in
            "$login"/[Ff][Uu][Zz][Uu][Kk][Uu][Ee]) conflict=$candidate;;
            "$login"/*) ;;
            *) die '所有者が一致しません。';;
        esac
        [ "$forked" = true ] || continue
        if is_fork "$candidate"; then
            repo=$candidate
            break
        fi
    done <<LIST
$candidates
LIST
    if [ -z "$repo" ]; then
        [ -z "$conflict" ] || die "別のリポジトリです: $conflict"
        repo=$login/fuzukue
        ask "GitHub: $login  作成先: $base/$repo  フォークを作成するには yes と入力: "
        [ "$reply" = yes ] || die '作成を中止しました。'
        current=$(gh api user --jq .login)
        [ "$current" = "$login" ] || die 'アカウントが変更されました。'
        created=$(gh api -X POST "repos/$canonical/forks" --jq .full_name)
        [ "$created" = "$repo" ] && is_fork "$repo" ||
            die 'フォークを確認できません。準備完了後に再実行してください。'
    fi
    printf 'GitHub: %s  clone: %s/%s\n' "$login" "$base" "$repo"
}
github_repo() {
    url=$(git config --local --get-all "remote.$1.url") || return 1
    case $url in
        https://github.com/*) slug=${url#https://github.com/};;
        git@github.com:*) slug=${url#git@github.com:};;
        ssh://git@github.com/*) slug=${url#ssh://git@github.com/};;
        *) return 1;;
    esac
    slug=${slug%/}
    slug=${slug%.git}
    case $slug in *[!a-zA-Z0-9_./-]*|*/*/*|/*|*/|../*|*/..) return 1;; */*) printf '%s' "$slug";; *) return 1;; esac
}
check_root() {
    [ "$(git rev-parse --is-inside-work-tree)" = true ] &&
        [ -z "$(git rev-parse --show-prefix)" ] || die 'Git 作業ツリーのルートを指定してください。'
}

case ${1-} in
    --fork) mode=2;;
    '') mode=;;
    *) die 'Usage: bootstrap-dev.sh [--fork]';;
esac
[ "$#" -le 1 ] || die 'Usage: bootstrap-dev.sh [--fork]'
[ -t 0 ] || die '対話端末で実行してください。'
git --version >/dev/null || die 'Git をインストールしてください。'
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR
if [ -z "$mode" ]; then
    ask '1) 本家を clone  2) 個人フォーク  3) 既存の開発環境 [1/2/3] '
    mode=$reply
fi
case $mode in 1|2|3) ;; *) die '選択を中止しました。';; esac
ask "作業ディレクトリのパス [$HOME/fuzukue] "
dest=${reply:-"$HOME/fuzukue"}
case $dest in
    /*) ;;
    '~/'*) dest=$HOME/${dest#??};;
    *) dest=$PWD/$dest;;
esac
if [ "$mode" = 3 ]; then
    cd "$dest"
    check_root
    origin=$(github_repo origin) || die 'origin を確認できません。'
    if [ "$origin" != "$canonical" ] && [ "$(github_repo upstream || :)" != "$canonical" ]; then
        need_gh
        is_fork "$origin" || die 'fuzukue のフォークではありません。'
    fi
else
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        die '保存先が存在します。既存の開発環境なら 3 を選択してください。'
    fi
    parent=${dest%/*}
    [ -d "${parent:-/}" ] && [ -w "${parent:-/}" ] || die '書き込める親ディレクトリを選択してください。'
    repo=$canonical
    if [ "$mode" = 2 ]; then find_fork; fi
    mkdir "$dest"
    git clone --origin origin "$base/$repo.git" "$dest"
    cd "$dest"
    check_root
    [ "$(github_repo origin)" = "$repo" ] || die 'origin が一致しません。'
    if [ "$mode" = 2 ]; then git remote add upstream "$base/$canonical.git"; fi
fi
[ -f scripts/install-dev.sh ] || die 'scripts/install-dev.sh (#140) がありません。対応する checkout を選択してください。'
exec sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)"
