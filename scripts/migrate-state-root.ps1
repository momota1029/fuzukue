param(
    [string]$Repository = '/home/momota1029/fuzukue',
    [string]$ProgramsDirectory = [Environment]::GetFolderPath('Programs'),
    [switch]$DryRun,
    [switch]$Rollback
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'migrate-self-update-windows.ps1')
$root = Join-Path $env:LOCALAPPDATA 'fuzukue'
$old = Get-SelfUpdateSourceRoot $root
$journal = "$root.root-migration"

function Write-SetupFile([string]$Path, [string]$Content, [Text.Encoding]$Encoding = [Text.UTF8Encoding]::new($false)) {
    $temporary = "$Path.migration-pending"
    [IO.File]::WriteAllText($temporary, $Content, $Encoding)
    if ([IO.File]::Exists($Path)) {
        [IO.File]::Replace($temporary, $Path, [NullString]::Value)
    } else {
        [IO.File]::Move($temporary, $Path)
    }
}

if ($DryRun) {
    if ($Rollback) { throw 'Select either -DryRun or -Rollback.' }
    if (!(Invoke-SelfUpdateRootMigration $root $ProgramsDirectory -DryRun)) { throw "Missing state root $old." }
    return
}

$lock = [IO.File]::Open("$root.root-migration.lock", 'OpenOrCreate', 'ReadWrite', 'None')
try {
    if (!$Rollback) {
        if (!(Invoke-SelfUpdateRootMigration $root $ProgramsDirectory)) { throw "Missing state root $old." }
        return
    }

    Assert-SelfUpdateClosed @($old, $root)
    $plan = [IO.File]::ReadAllText((Join-Path $journal 'plan.json')) | ConvertFrom-Json
    if (!$plan.wsl -or $plan.source -ne $old -or $plan.destination -ne $root) {
        throw "Unexpected migration plan at $journal."
    }
    $sourceExists = [IO.Directory]::Exists($old)
    $destinationExists = [IO.Directory]::Exists($root)
    $retiredExists = [IO.Directory]::Exists($plan.retired)
    if ((!$sourceExists -and !$destinationExists) -or ($sourceExists -and $destinationExists -and $retiredExists)) {
        throw "The migration directories no longer match $journal. Resolve the collision before rolling back."
    }
    $wsl = @($plan.wsl)
    & wsl.exe @wsl rollback $plan.stamp
    if ($LASTEXITCODE -ne 0) { throw 'WSL reference rollback failed. Roll back the WSL state rename first.' }

    foreach ($entry in $plan.registrations) {
        switch ($entry.kind) {
            'shortcut' { [IO.File]::Copy($entry.backup, $entry.path, $true) }
            'task' {
                $task = Get-ScheduledTask -TaskName $entry.name -TaskPath $entry.path
                if ($task.State -eq 'Running') { throw "Stop $($entry.path)$($entry.name) first." }
                # Restore actions without re-registering the task or requiring its credentials.
                [xml]$original = [IO.File]::ReadAllText($entry.backup)
                $actions = @($original.Task.Actions.ChildNodes)
                if ($entry.relocate) {
                    for ($i = 0; $i -lt $task.Actions.Count; $i++) {
                        if ($actions[$i].LocalName -ne 'Exec') { continue }
                        $task.Actions[$i].Execute = [string]$actions[$i].Command
                        $task.Actions[$i].Arguments = [string]$actions[$i].Arguments
                        $task.Actions[$i].WorkingDirectory = [string]$actions[$i].WorkingDirectory
                    }
                    $null = Set-ScheduledTask -TaskName $entry.name -TaskPath $entry.path -Action $task.Actions
                }
                if ($entry.enabled -and !$task.Settings.Enabled) { $null = $task | Enable-ScheduledTask }
            }
            'run' {
                $null = New-ItemProperty -LiteralPath $entry.path -Name $entry.name -Value $entry.value -PropertyType $entry.valueKind -Force
            }
        }
    }
    if (![IO.Directory]::Exists($old)) { [IO.Directory]::Move($root, $old) }
    $files = Join-Path $journal 'files'
    if ([IO.Directory]::Exists($files)) {
        foreach ($backup in (Get-ChildItem -LiteralPath $files -File -Recurse -Force)) {
            [IO.File]::Copy($backup.FullName, (Join-Path $old $backup.FullName.Substring($files.Length + 1)), $true)
        }
    }
    if ($retiredExists) { [IO.Directory]::Move($plan.retired, $root) }
    if (![IO.File]::Exists((Join-Path $old 'self-update.json'))) {
        throw "Rollback verification failed. Inspect $journal."
    }
    Remove-Item -LiteralPath $journal -Recurse
    Write-Host "Restored $old"
} finally {
    $lock.Dispose()
}
