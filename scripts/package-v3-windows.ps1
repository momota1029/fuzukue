# Called by fuzukue-v3.ps1 Package. Keep the same relative paths used by Demo.
param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Fonts,
    [Parameter(Mandatory)][string]$Yulang,
    [Parameter(Mandatory)][string]$FuzukueTarget,
    [Parameter(Mandatory)][string]$YulangTarget
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$Destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $Destination) { throw "Choose a new directory. Already exists: $Destination" }
$Fonts = (Resolve-Path -LiteralPath $Fonts).ProviderPath
$files = [ordered]@{
    'data/scripts/fuzukue-v3.ps1' = "$PSScriptRoot/fuzukue-v3.ps1"
    'data/target/release/fuzukue-v3-server.exe' = "$FuzukueTarget/release/fuzukue-v3-server.exe"
    'data/target/release/fuzukue-v3-client.exe' = "$FuzukueTarget/release/fuzukue-v3-client.exe"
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
    'README.txt' = "$PSScriptRoot/fuzukue-v3-windows.txt"
    'Start.cmd' = "$PSScriptRoot/fuzukue-v3-demo.cmd"
}

# Validate before creating the folder. Copy the launcher last, never overwrite.
foreach ($source in $files.Values) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) { throw "Missing $source" }
}
foreach ($file in $files.GetEnumerator()) {
    $path = Join-Path $Destination $file.Key
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $path))
    [IO.File]::Copy($file.Value, $path)
}
Write-Host "Demo: $Destination\Start.cmd"
