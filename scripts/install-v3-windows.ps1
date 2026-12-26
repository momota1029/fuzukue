#requires -Version 5.1
# Distributed as Install.ps1 beside Start.exe, the command shims and data.
# No elevation, startup services or changes to the document/profile directory.
[CmdletBinding()]
param(
    [switch]$NoPath,
    [string]$ShortcutDirectory = [Environment]::GetFolderPath('Programs')
)

$ErrorActionPreference = 'Stop'
if (!$env:LOCALAPPDATA -or ![IO.Path]::IsPathRooted($env:LOCALAPPDATA)) {
    throw 'LOCALAPPDATA が見つかりません。通常のユーザーで実行してください。'
}
$programs = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Programs'))
$destination = Join-Path $programs 'Fuzukue-v3'
$command = Join-Path $destination 'fuzukue.cmd'
$marker = '.fuzukue-v3.manifest'
$encoding = [Text.UTF8Encoding]::new($false)

function Test-V3PlainItem([IO.FileSystemInfo]$Item) {
    if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "リンクやジャンクションは扱えません。変更を中止しました。 $($Item.FullName)"
    }
}

function Get-V3Contents([IO.DirectoryInfo]$Folder) {
    Test-V3PlainItem $Folder
    foreach ($entry in $Folder.GetFileSystemInfos()) {
        Test-V3PlainItem $entry
        $entry
        if ($entry -is [IO.DirectoryInfo]) { Get-V3Contents $entry }
    }
}

# Include directories too. A new user file, even an empty folder, prevents
# replacement of the old installation. Do not trust paths from the marker.
function Get-V3Manifest([string]$Folder) {
    [string[]]$lines = foreach ($item in (Get-V3Contents $Folder)) {
        $name = $item.FullName.Substring($Folder.Length + 1)
        if ($name -eq $marker) { continue }
        if ($item -is [IO.DirectoryInfo]) {
            "directory $name"
        } else {
            $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $item.FullName).Hash
            "$digest $name"
        }
    }
    [Array]::Sort($lines, [StringComparer]::Ordinal)
    return "Fuzukue-v3 user installation v1`n" + ($lines -join "`n")
}

# v1 used Sort-Object. Windows PowerShell 5.1 and PowerShell 7 put
# fuzukue\LICENSE and fuzukue-apps\LICENSE in opposite orders when
# their digests match. Compare every entry exactly, including duplicates.
function Test-V3Manifest([string]$Recorded, [string]$Actual) {
    $header = "Fuzukue-v3 user installation v1`n"
    if (!$Recorded.StartsWith($header, [StringComparison]::Ordinal)) { return $false }
    [string[]]$lines = $Recorded.Substring($header.Length).Split("`n")
    [Array]::Sort($lines, [StringComparer]::Ordinal)
    return [String]::Equals($header + ($lines -join "`n"), $Actual, [StringComparison]::Ordinal)
}

function Assert-V3Install([string]$Folder) {
    $manifest = Join-Path $Folder $marker
    $message = "既存のフォルダを確認できないか、内容が変更されています。上書きせず中止しました。内容を確認して別の場所に退避してください。 $Folder"
    if (![IO.Directory]::Exists($Folder)) { throw $message }
    Test-V3PlainItem ([IO.DirectoryInfo]::new($Folder))
    if (![IO.File]::Exists($manifest) -or ![IO.File]::Exists((Join-Path $Folder 'fuzukue.cmd'))) {
        throw $message
    }
    $file = [IO.FileInfo]::new($manifest)
    Test-V3PlainItem $file
    if ($file.Length -gt 1MB -or !(Test-V3Manifest ([IO.File]::ReadAllText($manifest)) (Get-V3Manifest $Folder))) {
        throw $message
    }
}

function Get-V3UpdatedPath([string]$Current, [string]$Bin) {
    if ($Bin.Contains(';')) { throw 'インストール先に ; が含まれるため PATH に追加できません。' }
    foreach ($part in $Current.Split(';')) {
        $path = [Environment]::ExpandEnvironmentVariables($part.Trim().Trim('"')).TrimEnd('\','/')
        if ($path -eq $Bin) { return $Current }
    }
    if (!$Current) { return $Bin }
    if ($Current.EndsWith(';')) { return "$Current$Bin" }
    return "$Current;$Bin"
}

function Add-V3UserPath([string]$Bin) {
    # Preserve %NAME% references and REG_EXPAND_SZ in the existing user PATH.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $kind = if ($null -eq $raw) { [Microsoft.Win32.RegistryValueKind]::ExpandString } else { $key.GetValueKind('Path') }
        if ($kind -notin 'String','ExpandString') { throw 'ユーザー PATH の形式を確認してください。' }
        $next = Get-V3UpdatedPath ([string]$raw) $Bin
        if ($next -ceq $raw) { return }
        if ($next.Length -ge 32767) { throw 'ユーザー PATH が長すぎます。' }
        $key.SetValue('Path', $next, $kind)
    } finally {
        $key.Dispose()
    }
    # Notify Explorer so new terminals inherit the change.
    try {
        if (!('FuzukueV3.EnvironmentUpdate' -as [type])) {
            Add-Type -Namespace FuzukueV3 -Name EnvironmentUpdate -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern System.IntPtr SendMessageTimeout(System.IntPtr window, uint message,
    System.IntPtr wParam, string data, uint flags, uint timeout, out System.IntPtr result);
'@
        }
        $result = [IntPtr]::Zero
        $sent = [FuzukueV3.EnvironmentUpdate]::SendMessageTimeout([IntPtr]0xffff, 0x1a, [IntPtr]::Zero, 'Environment', 2, 2000, [ref]$result)
        if ($sent -eq [IntPtr]::Zero) { throw 'No acknowledgement' }
    } catch {
        Write-Warning 'PATH の変更が反映されない場合は、サインアウトして入り直してください。'
    }
}

foreach ($existing in @(Get-Command -Name 'fuzukue' -All -ErrorAction SilentlyContinue)) {
    if ($existing.CommandType -ne 'Application' -or $existing.Path -ne $command) {
        throw "別の fuzukue が見つかりました。変更を中止しました。Get-Command fuzukue -All で確認してください。 $($existing.Source)"
    }
}

$update = Test-Path -LiteralPath $destination
if ($update) { Assert-V3Install $destination }
$wsl = Test-Path -LiteralPath "$PSScriptRoot\Start-WSL.cmd" -PathType Leaf
$required = @(
    'Start.exe', 'Start.cmd', 'data\scripts\fuzukue-v3.ps1',
    'data\scripts\fuzukue-v3-local-tray.ps1', 'data\scripts\fuzukue-v3-tray-ui.ps1',
    'data\scripts\fuzukue-v3-tray-control.ps1', 'data\scripts\fuzukue-v3-tray.ps1',
    'data\target\release\fuzukue-v3-server.exe',
    'data\target\release\yulang-lsp.exe', 'data\target\release\yumark-app.exe', 'data\target\release\examples\yumark_canvas.exe',
    'data\fonts\latinmodern-math.otf', 'data\fonts\HaranoAjiMincho-Regular.otf',
    'data\fonts\HaranoAjiGothic-Medium.otf', 'data\examples\yumark_structure\main.yu',
    'data\examples\yumark_slides\main.yu'
)
if ($wsl) {
    $required += @('Start-WSL.cmd', 'data\scripts\demo-v3-wsl.sh', 'data\linux\fuzukue-v3-server', 'data\linux\yumark_canvas')
}
foreach ($name in $required) {
    $file = [IO.FileInfo]::new((Join-Path $PSScriptRoot $name))
    if (!$file.Exists -or $file.Length -eq 0) {
        throw "配布物の $name が見つからないか空です。配布フォルダを展開し直してください。"
    }
}

$launcher = @'
@echo off
setlocal DisableDelayedExpansion
if not "%~2"=="" goto usage
if "%~1"=="" goto local
if /i "%~1"=="--wsl" goto wsl
if /i "%~1"=="--github-login" goto github_login
:usage
echo Usage: fuzukue [--wsl ^| --github-login] 1>&2
exit /b 2
:github_login
start "" /wait "%~dp0Start.exe" --github-login
exit /b %errorlevel%
:wsl
if exist "%~dp0Start-WSL.cmd" goto launch_wsl
echo This package does not include Start-WSL.cmd. Install the WSL edition. 1>&2
exit /b 1
:launch_wsl
start "" "%~dp0Start.exe" --wsl
exit /b %errorlevel%
:local
start "" "%~dp0Start.exe"
'@

Test-V3PlainItem ([IO.Directory]::CreateDirectory($programs))
$tag = [Guid]::NewGuid().ToString('N')
$stage = Join-Path $programs "Fuzukue-v3-new-$tag"
$old = Join-Path $programs "Fuzukue-v3-previous-$tag"
$null = New-Item -ItemType Directory -Path $stage
try {
    # Only the package payload is copied. Never include nearby personal files.
    $data = Join-Path $PSScriptRoot 'data'
    $null = [IO.Directory]::CreateDirectory((Join-Path $stage 'data'))
    $items = @(Get-V3Contents $data)
    foreach ($name in 'Start.exe','Start.cmd','Start-WSL.cmd','README.txt') {
        $item = [IO.FileInfo]::new((Join-Path $PSScriptRoot $name))
        if ($item.Exists) { Test-V3PlainItem $item; $items += $item }
    }
    foreach ($item in $items) {
        $target = Join-Path $stage $item.FullName.Substring($PSScriptRoot.Length + 1)
        if ($item -is [IO.DirectoryInfo]) {
            $null = [IO.Directory]::CreateDirectory($target)
        } else {
            [IO.File]::Copy($item.FullName, $target)
        }
    }
    [IO.File]::WriteAllText((Join-Path $stage 'fuzukue.cmd'), ($launcher -replace "\r?\n", "`r`n") + "`r`n", [Text.Encoding]::ASCII)
    [IO.File]::WriteAllText((Join-Path $stage $marker), (Get-V3Manifest $stage), $encoding)

    # Both moves are on the same volume. A locked binary or a failed swap
    # must leave the old copy available, and never replace an unknown path.
    if ($update) {
        Assert-V3Install $destination
        [IO.Directory]::Move($destination, $old)
    }
    try {
        [IO.Directory]::Move($stage, $destination)
    } catch {
        if ($update) { [IO.Directory]::Move($old, $destination) }
        throw
    }
} finally {
    if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage, $true) }
}
if ($update) {
    try {
        Assert-V3Install $old
        [IO.Directory]::Delete($old, $true)
    } catch {
        Write-Warning "前の版を残しました。アプリを閉じてから内容を確認してください。 $old"
    }
}

# Migrate only our original shortcut. Do not replace custom links.
if ($ShortcutDirectory) {
    $shortcut = Join-Path $ShortcutDirectory 'Fuzukue v3.lnk'
    $pending = Join-Path $ShortcutDirectory "Fuzukue-$tag.lnk"
    $entry = Join-Path $destination 'Start.exe'
    $icon = "$entry,0"
    try {
        if (Test-Path -LiteralPath $shortcut -PathType Leaf) {
            $shell = New-Object -ComObject WScript.Shell
            $link = $shell.CreateShortcut($shortcut)
            $oldEntry = Join-Path $destination 'Start.cmd'
            $oldClient = Join-Path $destination 'data\target\release\fuzukue-v3-client.exe'
            $oldIcon = $link.IconLocation -replace ',\s*0$', ''
            if ($update -and $link.TargetPath -in $oldEntry,$entry -and
                    $oldIcon -in '',$oldEntry,$oldClient,$entry -and
                    !$link.Arguments -and $link.WorkingDirectory -eq $destination -and
                    $link.Description -eq 'Fuzukue v3') {
                $link.TargetPath = $entry
                $link.IconLocation = $icon
                $link.Save()
            }
        } elseif (!(Test-Path -LiteralPath $shortcut)) {
            $null = [IO.Directory]::CreateDirectory($ShortcutDirectory)
            $shell = New-Object -ComObject WScript.Shell
            $link = $shell.CreateShortcut($pending)
            $link.TargetPath = $entry
            $link.WorkingDirectory = $destination
            $link.IconLocation = $icon
            $link.Description = 'Fuzukue v3'
            $link.Save()
            [IO.File]::Move($pending, $shortcut)
            Write-Host "ショートカット　$shortcut"
        }
    } catch {
        Write-Warning "ショートカットを作成できません。$command から起動できます。$($_.Exception.Message)"
    } finally {
        if ([IO.File]::Exists($pending)) { [IO.File]::Delete($pending) }
    }
}

Write-Host "インストール先　$command"
if ($NoPath) {
    Write-Host 'ユーザー PATH は変更していません。'
} else {
    Add-V3UserPath $destination
    Write-Host 'ターミナルを閉じて開き直し、fuzukue を実行してください。'
}
if ($wsl) { Write-Host '起動時に［Windows + WSL］を選ぶと、両方の原稿を開けます。' }
Write-Host 'GitHub CLI を用意すると、設定の［GitHub］からログインできます。端末では fuzukue --github-login も使えます。'
