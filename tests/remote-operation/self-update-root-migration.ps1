# Run from Windows PowerShell. The fixture uses only temporary directories.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\..\scripts\migrate-self-update-windows.ps1')

function Assert-Equal($Actual, $Expected) {
    if ($Actual -cne $Expected) { throw "Expected <$Expected>, got <$Actual>." }
}

function Write-SetupFile($Path, $Content, $Encoding = [Text.UTF8Encoding]::new($false)) {
    [IO.File]::WriteAllText($Path, $Content, $Encoding)
}

function Get-CimInstance($ClassName) {
    if ($script:running) { @{ Name = 'fuzukue-client.exe'; ProcessId = 12345 } }
}

function Get-RootRegistrationPlan {
    @{ kind = 'shortcut'; path = 'Fixture Start Menu.lnk'; relocate = $true }
    @{ kind = 'task'; path = '\'; name = 'Fixture task'; relocate = $true }
}

function wsl.exe {
    $global:LASTEXITCODE = 0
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
    $null = [IO.Directory]::CreateDirectory((Join-Path $old 'update-install'))
    $toml = 'directory = "{0}\\server"' -f $old.Replace('\', '\\')
    $verbatim = '\\?\' + $old.ToLowerInvariant() + '\workspace-windows'
    $units = @($verbatim.ToCharArray() | ForEach-Object { [int]$_ })
    $job = 'windows\toryo\state.json'
    $json = ConvertTo-Json -InputObject (@{ workspace = "$old\workspace-windows"; other = "$old-other\workspace"; encoded = $units })
    $profile = '{"distro":"Fixture","user":"fixture","state":"/home/fixture/.local/state/fuzukue-self-update","repository":"/home/fixture/fuzukue"}'
    Write-SetupFile (Join-Path $old 'self-update.json') $profile
    Write-SetupFile (Join-Path $old 'update-install\state.json') '{}'
    Write-SetupFile (Join-Path $root 'retired.txt') 'old installation'
    Write-SetupFile (Join-Path $old 'server\config.toml') $toml ([Text.Encoding]::Unicode)
    Write-SetupFile (Join-Path $old $job) $json

    $script:running = $true
    $refused = $false
    try { Assert-SelfUpdateClosed @($old, $root) }
    catch { $refused = $_.Exception.Message -like '*Close Fuzukue*12345*' }
    Assert-Equal $refused $true
    $script:running = $false

    $preview = Invoke-SelfUpdateRootMigration $root $temp -DryRun 6>&1 | Out-String
    foreach ($change in @("Rename $old -> $root", "Rewrite $(Join-Path $old $job)",
            'Rewrite shortcut Fixture Start Menu.lnk', 'Rewrite task \ Fixture task')) {
        if (!$preview.Contains($change)) { throw "Missing preview entry: $change" }
    }
    Assert-Equal ([IO.File]::Exists((Join-Path $root 'retired.txt'))) $true
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $old $job))) $json
    Assert-Equal ([IO.Directory]::Exists("$root.root-migration")) $false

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
    Assert-Equal ([IO.File]::ReadAllBytes((Join-Path $root 'server\config.toml'))[0]) 255
    $state = [IO.File]::ReadAllText((Join-Path $root $job)) | ConvertFrom-Json
    Assert-Equal $state.workspace "$root\workspace-windows"
    Assert-Equal $state.other "$old-other\workspace"
    Assert-Equal (-join ($state.encoded | ForEach-Object { [char]$_ })) ('\\?\' + $root + '\workspace-windows')
    Assert-Equal (Convert-InstallRoot ($old.Replace('\', '/') + '/update-feed') $old $root) ($root.Replace('\', '/') + '/update-feed')
    Write-Output 'Windows root migration fixture passed.'
} finally {
    if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
}
