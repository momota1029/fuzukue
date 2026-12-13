#requires -Version 5.1
[CmdletBinding()]
param([switch]$Fork, [string]$Distro)

$ErrorActionPreference = 'Stop'
$canonical = 'momota1029/fuzukue'
$base = 'https://github.com'

function Invoke-GitHub {
    & gh @args
    if ($LASTEXITCODE -ne 0) { throw 'GitHub CLI の処理に失敗しました。' }
}

function Get-Account {
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        throw 'GitHub CLI (gh) をインストールしてください。'
    }
    $env:GH_HOST = 'github.com'
    $account = gh api user --jq .login
    if ($LASTEXITCODE -ne 0) {
        if ((Read-Host 'gh auth login で github.com にログインしますか [y/N]') -notmatch '^(y|yes)$') {
            throw '中止しました。'
        }
        Invoke-GitHub auth login --hostname github.com | Out-Host
        $account = Invoke-GitHub api user --jq .login
    }
    if (!$account -or $account -notmatch '^[a-z0-9-]+$') { throw 'アカウントを確認できません。' }
    return $account
}

function Test-Fork([string]$Repo) {
    $source = Invoke-GitHub api "repos/$Repo" --jq '(.source.full_name // .parent.full_name // false)'
    return ($source -eq $canonical)
}

function Get-PersonalFork {
    $account = Get-Account
    if ($account -eq 'momota1029') { throw '本家の所有者は 1 を選択してください。' }
    $target = "$account/fuzukue"
    $conflict = $false
    $owned = Invoke-GitHub api --paginate 'user/repos?affiliation=owner&per_page=100' --jq '.[] | [.full_name,.fork] | @tsv'
    foreach ($line in $owned) {
        $repo, $isFork = $line -split "`t"
        if ($repo -notlike "$account/*") { throw '所有者が一致しません。' }
        if ($repo -eq $target) { $conflict = $true }
        if ($isFork -eq 'true' -and (Test-Fork $repo)) { return $repo }
    }
    if ($conflict) { throw "別のリポジトリです: $target" }
    Write-Host "GitHub: $account  作成先: $base/$target"
    if ((Read-Host 'フォークを作成するには yes と入力') -cne 'yes') { throw '作成を中止しました。' }
    if ((Invoke-GitHub api user --jq .login) -ne $account) { throw 'アカウントが変更されました。' }
    $created = Invoke-GitHub api -X POST "repos/$canonical/forks" --jq .full_name
    if ($created -ne $target -or !(Test-Fork $target)) {
        throw 'フォークを確認できません。準備完了後に再実行してください。'
    }
    return $target
}

function Get-RemoteRepo([string]$Name) {
    $url = @(git config --local --get-all "remote.$Name.url")
    if ($LASTEXITCODE -eq 0 -and $url.Count -eq 1 -and
        $url[0] -cmatch '^(?:https://github\.com/|git@github\.com:|ssh://git@github\.com/)([a-zA-Z0-9-]+/[a-zA-Z0-9_.-]+?)(?:\.git)?/?$') {
        return $Matches[1]
    }
}

if ([Console]::IsInputRedirected -or ![Environment]::UserInteractive) { throw '対話端末で実行してください。' }
if ($env:OS -eq 'Windows_NT' -and $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'Windows x64 の PowerShell で実行してください。'
}
if (!(Get-Command git -ErrorAction SilentlyContinue)) { throw 'Git for Windows をインストールしてください。' }
git --version | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Git for Windows を確認してください。' }
if (!(Get-Command wsl.exe -ErrorAction SilentlyContinue)) { throw 'WSL2 をセットアップしてください。' }
$rows = wsl.exe --list --verbose
if ($LASTEXITCODE -ne 0) { throw 'WSL の一覧を取得できません。' }
$namePattern = if ($Distro) { [regex]::Escape($Distro) } else { '\S+' }
$prefix = if ($Distro) { '^\s*\*?\s*' } else { '^\s*\*\s*' }
$pattern = $prefix + '(' + $namePattern + ')\s+.+\s+2\s*$'
$selected = foreach ($row in $rows) {
    if (($row -replace "`0", '') -match $pattern) { $Matches[1] }
}
if (@($selected).Count -ne 1 -or !$selected) {
    throw '指定または既定のディストリビューションを WSL2 に設定してください。'
}
$Distro = $selected

$mode = if ($Fork) { '2' } else { Read-Host '1) 本家を clone  2) 個人フォーク  3) 既存の開発環境 [1/2/3]' }
if ($mode -notin '1','2','3') { throw '選択を中止しました。' }
$default = Join-Path $HOME 'fuzukue'
$dest = Read-Host "作業ディレクトリのパス [$default]"
if (!$dest) { $dest = $default }
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($dest)
foreach ($key in 'GIT_DIR','GIT_WORK_TREE','GIT_INDEX_FILE','GIT_COMMON_DIR') {
    Remove-Item "Env:$key" -ErrorAction SilentlyContinue
}
if ($mode -ne '3') {
    if (Test-Path -LiteralPath $dest) { throw '保存先が存在します。既存の開発環境なら 3 を選択してください。' }
    if (!(Test-Path -LiteralPath (Split-Path -Parent $dest) -PathType Container)) {
        throw '既存の親ディレクトリを選択してください。'
    }
    $repo = if ($mode -eq '2') { Get-PersonalFork } else { $canonical }
    Write-Host "clone: $base/$repo"
    New-Item -ItemType Directory -Path $dest | Out-Null
    git clone --origin origin "$base/$repo.git" $dest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
Set-Location -LiteralPath $dest
$inside = git rev-parse --is-inside-work-tree
if ($LASTEXITCODE -ne 0 -or $inside -ne 'true') { throw 'Git 作業ツリーではありません。' }
$subdir = git rev-parse --show-prefix
if ($LASTEXITCODE -ne 0 -or $subdir) { throw '作業ツリーのルートを指定してください。' }
$origin = Get-RemoteRepo origin
if (!$origin) { throw 'origin を確認できません。' }
if ($mode -eq '3') {
    if ($origin -ne $canonical -and (Get-RemoteRepo upstream) -ne $canonical) {
        Get-Account | Out-Null
        if (!(Test-Fork $origin)) { throw 'fuzukue のフォークではありません。' }
    }
} else {
    if ($origin -ne $repo) { throw 'origin が一致しません。' }
    if ($mode -eq '2') {
        git remote add upstream "$base/$canonical.git"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}
$installer = Join-Path $dest 'scripts/install-dev.ps1'
if (!(Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'scripts/install-dev.ps1 (#140) がありません。' }
$checkout = wsl.exe --distribution $Distro --cd $dest --exec /bin/pwd -P
if ($LASTEXITCODE -ne 0 -or !$checkout -or $checkout -notmatch '^/') {
    throw 'WSL2 で作業ディレクトリを確認できません。'
}
$pass = @('-Distro', $Distro, '-TrustedCheckout', $checkout)
$engine = (Get-Process -Id $PID).Path
& $engine -NoProfile -ExecutionPolicy Bypass -File $installer @pass
exit $LASTEXITCODE
