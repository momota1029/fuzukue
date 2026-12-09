# Run from Windows PowerShell. The fixture uses only temporary directories.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\..\scripts\migrate-self-update-windows.ps1')

function Assert-Equal($Actual, $Expected) {
    if ($Actual -cne $Expected) { throw "Expected <$Expected>, got <$Actual>." }
}

function Write-SetupFile($Path, $Content) {
    [IO.File]::WriteAllText($Path, $Content)
}

function Get-CimInstance($ClassName) {
    @{ Name = 'fuzukue-client.exe'; ProcessId = 12345 }
}

$temp = Join-Path ([IO.Path]::GetTempPath()) ('fuzukue-migration-' + [guid]::NewGuid().ToString('N'))
try {
    $root = Join-Path $temp 'fuzukue'
    $old = Get-SelfUpdateSourceRoot $root
    $backup = Join-Path $temp 'fuzukue.retired-fixture'
    $journal = Join-Path $temp 'journal'
    $null = [IO.Directory]::CreateDirectory($root)
    $null = [IO.Directory]::CreateDirectory((Join-Path $old 'windows\toryo'))
    $null = [IO.Directory]::CreateDirectory((Join-Path $old 'server'))
    $toml = 'directory = "{0}\\server"' -f $old.Replace('\', '\\')
    $json = ConvertTo-Json -InputObject (@{ workspace = "$old\workspace-windows"; other = "$old-other\workspace" })
    Write-SetupFile (Join-Path $root 'retired.txt') 'old installation'
    Write-SetupFile (Join-Path $old 'server\config.toml') $toml
    Write-SetupFile (Join-Path $old 'windows\toryo\state.json') $json

    $refused = $false
    try { Assert-SelfUpdateClosed @($old, $root) }
    catch { $refused = $_.Exception.Message -like '*Close Fuzukue*12345*' }
    Assert-Equal $refused $true

    # Simulate interruption just after the retirement rename.
    [IO.Directory]::Move($root, $backup)
    foreach ($pass in 1, 2) {
        Move-SelfUpdateRoot $old $root $backup
        Update-RootFiles $root $old $journal
    }
    Assert-Equal (Test-Path -LiteralPath $old) $false
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $backup 'retired.txt'))) 'old installation'
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $journal 'files\server\config.toml'))) $toml
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $root 'server\config.toml'))) ('directory = "{0}\\server"' -f $root.Replace('\', '\\'))
    $state = [IO.File]::ReadAllText((Join-Path $root 'windows\toryo\state.json')) | ConvertFrom-Json
    Assert-Equal $state.workspace "$root\workspace-windows"
    Assert-Equal $state.other "$old-other\workspace"
    Assert-Equal (Convert-InstallRoot ($old.Replace('\', '/') + '/update-feed') $old $root) ($root.Replace('\', '/') + '/update-feed')
    Write-Output 'Windows root migration fixture passed.'
} finally {
    if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
}
