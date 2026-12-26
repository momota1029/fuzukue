# Called by fuzukue-v3.ps1 Package. Keep the same relative paths used by Demo.
param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Fonts,
    [Parameter(Mandatory)][string]$Yulang,
    [Parameter(Mandatory)][string]$FuzukueTarget,
    [Parameter(Mandatory)][string]$YulangTarget,
    [string]$WslServer,
    [string]$WslCanvas,
    [string]$WslClient,
    [string]$WslApp
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $Destination) { throw "Choose a new directory. Already exists: $Destination" }
$Fonts = (Resolve-Path -LiteralPath $Fonts).ProviderPath
$files = [ordered]@{
    'data/scripts/fuzukue-v3.ps1' = "$PSScriptRoot/fuzukue-v3.ps1"
    'data/scripts/fuzukue-v3-local-tray.ps1' = "$PSScriptRoot/fuzukue-v3-local-tray.ps1"
    'data/scripts/fuzukue-v3-tray.ps1' = "$PSScriptRoot/fuzukue-v3-tray.ps1"
    'data/scripts/fuzukue-v3-tray-ui.ps1' = "$PSScriptRoot/fuzukue-v3-tray-ui.ps1"
    'data/scripts/fuzukue-v3-tray-control.ps1' = "$PSScriptRoot/fuzukue-v3-tray-control.ps1"
    'data/target/release/fuzukue-v3-server.exe' = "$FuzukueTarget/release/fuzukue-v3-server.exe"
    'data/target/release/yulang-lsp.exe' = "$YulangTarget/release/yulang-lsp.exe"
    'data/target/release/yumark-app.exe' = "$YulangTarget/release/yumark-app.exe"
    'data/target/release/examples/yumark_canvas.exe' = "$YulangTarget/release/examples/yumark_canvas.exe"
    'data/fonts/latinmodern-math.otf' = "$Fonts/latinmodern-math.otf"
    'data/fonts/HaranoAjiMincho-Regular.otf' = "$Fonts/HaranoAjiMincho-Regular.otf"
    'data/fonts/HaranoAjiGothic-Medium.otf' = "$Fonts/HaranoAjiGothic-Medium.otf"
    'data/fonts/LatinModernMath-LICENSE.txt' = "$Yulang/web/playground/fonts/LatinModernMath-LICENSE.txt"
    'data/fonts/HaranoAji-LICENSE.txt' = "$Yulang/web/playground/fonts/HaranoAji-LICENSE.txt"
    'data/examples/yumark_structure/main.yu' = "$Yulang/examples/yumark_structure/main.yu"
    'data/examples/yumark_slides/main.yu' = "$Yulang/examples/yumark_slides/main.yu"
    'data/licenses/yulang/LICENSE-MIT' = "$Yulang/LICENSE-MIT"
    'data/licenses/yulang/LICENSE-APACHE' = "$Yulang/LICENSE-APACHE"
    'data/licenses/fuzukue/LICENSE-MIT' = "$repo/LICENSE-MIT"
    'data/licenses/fuzukue/LICENSE-APACHE' = "$repo/LICENSE-APACHE"
    'data/licenses/fuzukue/NOTICE' = "$repo/NOTICE"
    'data/licenses/fuzukue/THIRD_PARTY_NOTICES' = "$repo/THIRD_PARTY_NOTICES"
    'Install.ps1' = "$PSScriptRoot/install-v3-windows.ps1"
    'README.txt' = "$PSScriptRoot/fuzukue-v3-windows.txt"
    'Start.cmd' = "$PSScriptRoot/fuzukue-v3-demo.cmd"
}

if ($env:FUZUKUE_RELEASE_APPS) {
    foreach ($key in 'manuscript','writing','research','book','reading') {
        $files["data/skills/v3-$key/SKILL.md"] = "$env:FUZUKUE_RELEASE_APPS/skills/v3-$key/SKILL.md"
    }
    foreach ($name in 'LICENSE-MIT','LICENSE-APACHE','NOTICE') {
        $files["data/licenses/fuzukue-apps/$name"] = "$env:FUZUKUE_RELEASE_APPS/$name"
    }
}

# Keep the optional body slots and their redistribution license together.
# Earlier Yulang checkouts only supply the three required fonts.
$roman = [ordered]@{
    'data/fonts/LatinModern-LICENSE.txt' = "$Yulang/web/playground/fonts/LatinModern-LICENSE.txt"
}
foreach ($name in @('lmroman10-regular', 'lmroman10-bold', 'lmroman8-regular', 'lmromancaps10-regular', 'lmroman7-regular')) {
    $roman["data/fonts/$name.otf"] = "$Fonts/$name.otf"
}
$complete = $true
foreach ($source in $roman.Values) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf) -or (Get-Item -LiteralPath $source).Length -eq 0) {
        $complete = $false
        break
    }
}
if ($complete) {
    foreach ($file in $roman.GetEnumerator()) { $files[$file.Key] = $file.Value }
}

if (Test-Path -LiteralPath "$Fonts/FuzukueSymbols-Regular.otf" -PathType Leaf) {
    if (!$complete) { throw 'Incomplete Latin Modern font bundle' }
    foreach ($name in (Get-Content -LiteralPath "$PSScriptRoot/release/tex-fonts.txt")) {
        $files["data/fonts/$name"] = "$Fonts/$name"
    }
}

if ($WslServer -or $WslCanvas) {
    if (!$WslServer -or !$WslCanvas) { throw 'Pass both -WslServer and -WslCanvas.' }
    $files['data/linux/fuzukue-v3-server'] = (Resolve-Path -LiteralPath $WslServer).ProviderPath
    $files['data/linux/yumark_canvas'] = (Resolve-Path -LiteralPath $WslCanvas).ProviderPath
    $files['data/scripts/demo-v3-wsl.sh'] = "$PSScriptRoot/demo-v3-wsl.sh"
    $files['Start-WSL.cmd'] = "$PSScriptRoot/fuzukue-v3-wsl.cmd"
}

if ($WslClient -or $WslApp) {
    if (!$WslClient -or !$WslApp -or !$WslServer) {
        throw 'Native WSL installation needs -WslClient, -WslApp, -WslServer and -WslCanvas.'
    }
    $files['data/linux/fuzukue-v3-client'] = (Resolve-Path -LiteralPath $WslClient).ProviderPath
    $files['data/linux/yulang-lsp'] = Join-Path (Split-Path -Parent (Resolve-Path -LiteralPath $WslApp).ProviderPath) 'yulang-lsp'
    $files['data/linux/yumark-app'] = (Resolve-Path -LiteralPath $WslApp).ProviderPath
    $files['data/scripts/start-v3-linux.sh'] = "$PSScriptRoot/start-v3-linux.sh"
    $files['Install.sh'] = "$PSScriptRoot/install-v3-linux.sh"
}

# The GUI also handles double-clicks and --wsl. Copy it once, last.
$files['Start.exe'] = "$FuzukueTarget/release/fuzukue-v3-client.exe"

# Validate before creating the folder. Never overwrite.
foreach ($source in $files.Values) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing $source" }
}
foreach ($file in $files.GetEnumerator()) {
    $path = Join-Path $Destination $file.Key
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $path))
    if ($file.Key.EndsWith('.sh')) {
        # A Windows checkout may use CRLF. Bash needs LF without a BOM.
        $script = [IO.File]::ReadAllText($file.Value).Replace("`r`n", "`n")
        [IO.File]::WriteAllText($path, $script, [Text.UTF8Encoding]::new($false))
    } else {
        [IO.File]::Copy($file.Value, $path)
    }
}
Write-Host "Start: $Destination\Start.exe"
