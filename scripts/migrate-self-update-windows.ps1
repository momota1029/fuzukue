# Dot-sourced by install-self-update-windows.ps1.
function Get-SelfUpdateSourceRoot([string]$Destination) {
    Join-Path (Split-Path -Parent $Destination) 'Fuzukue-SelfUpdate'
}

function Get-RootPattern([string]$Path) {
    # Match native, forward-slash, and JSON/TOML-escaped Windows paths.
    [regex]::Escape($Path) -replace '\\\\', '[\\/]+'
}

function Convert-InstallRoot([string]$Value, [string]$OldRoot, [string]$NewRoot) {
    if (!$Value) { return $Value }
    $pattern = (Get-RootPattern $OldRoot) + '(?=$|[\\/\s"'';,])'
    [regex]::Replace($Value, $pattern, {
        param($match)
        if ($match.Value.Contains('\\')) { return $NewRoot.Replace('\', '\\') }
        if ($match.Value.Contains('/')) { return $NewRoot.Replace('\', '/') }
        return $NewRoot
    }, 'IgnoreCase')
}

function Convert-EncodedInstallRoot([string]$Value, [string]$OldRoot, [string]$NewRoot) {
    # Toryo stores Windows PathBufs as UTF-16 arrays, including verbatim local paths.
    $upper = $OldRoot.ToUpperInvariant()
    $lower = $OldRoot.ToLowerInvariant()
    $units = for ($i = 0; $i -lt $OldRoot.Length; $i++) {
        if ($OldRoot[$i] -eq '\') { '92' }
        elseif ($upper[$i] -cne $lower[$i]) { '(?:{0}|{1})' -f [int]$upper[$i], [int]$lower[$i] }
        else { [int]$OldRoot[$i] }
    }
    $prefix = $units -join ',\s*'
    $replacement = ($NewRoot.ToCharArray() | ForEach-Object { [int]$_ }) -join ','
    $pattern = "(\[\s*(?:92,\s*92,\s*63,\s*92,\s*)?)$prefix(?=\s*(?:\]|,\s*(?:92|47)\b))"
    [regex]::Replace($Value, $pattern, ('${1}' + $replacement))
}

function Test-InstallReference([string[]]$Values, [string[]]$Roots) {
    foreach ($path in $Roots) {
        $pattern = (Get-RootPattern $path) + '(?=$|[\\/\s"'';,])'
        foreach ($value in $Values) {
            if ($value -match $pattern) { return $true }
        }
    }
    return $false
}

function Assert-SelfUpdateClosed([string[]]$Roots) {
    foreach ($process in (Get-CimInstance Win32_Process)) {
        if ($process.Name -match '^(?:fuzukue(?:-[^.]+)?|toryo(?:-[^.]+)?|secretaire)\.exe$' -or
            ($process.Name -match '^(powershell|pwsh|wscript|cscript)\.exe$' -and
                $process.ProcessId -ne $PID -and
                (Test-InstallReference @($process.ExecutablePath, $process.CommandLine) $Roots))) {
            throw "Close Fuzukue and wait for its workers to stop before migrating (PID $($process.ProcessId))."
        }
    }
    foreach ($path in $Roots) {
        foreach ($name in 'self-update-session.lock', 'self-update-setup.lock', 'session.lock', 'remote-child.lock', 'worker-owner.lock') {
            $lock = Join-Path $path $name
            if ([IO.File]::Exists($lock)) {
                try { [IO.File]::Open($lock, 'Open', 'ReadWrite', 'None').Dispose() }
                catch [IO.IOException] { throw "Close Fuzukue and wait for its workers to stop before migrating ($lock)." }
            }
        }
    }
}

function Convert-MigrationPaths([string]$Value, [string]$OldRoot, [string]$Root) {
    $Value = Convert-InstallRoot $Value $OldRoot $Root
    $Value = Convert-InstallRoot $Value ('%LOCALAPPDATA%\' + (Split-Path -Leaf $OldRoot)) ('%LOCALAPPDATA%\' + (Split-Path -Leaf $Root))
    if ($oldWslState) {
        $Value = Convert-InstallRoot $Value $oldWslState $newWslState
        $Value = Convert-InstallRoot $Value $oldWslState.Replace('/', '\') $newWslState.Replace('/', '\')
    }
    return $Value
}

function Update-RootFiles([string]$Root, [string]$OldRoot, [string]$Journal, [string]$Destination = $Root, [switch]$DryRun) {
    $directories = @($Root)
    while ($directories.Count) {
        $directory = $directories[0]
        $directories = @($directories | Select-Object -Skip 1)
        foreach ($item in (Get-ChildItem -LiteralPath $directory -Force)) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
            if ($item.PSIsContainer) {
                if ($item.Name -notin 'work', 'target', '.git', 'versions', 'tmp', 'build-cache', 'release-work', 'update-feed') {
                    $directories += $item.FullName
                }
                continue
            }
            if ($item.Extension -notin '.json', '.toml', '.conf', '.ps1', '.cmd', '.bat', '.sh', '.vbs' -and
                $item.Name -notin 'update-feed-source', 'environment-management', 'workspace-repository' -and
                ($item.Name -ne 'SKILL.md' -or $directory -notmatch '[\\/]skills[\\/]')) { continue }
            $path = $item.FullName
            $reader = [IO.StreamReader]::new($path, [Text.UTF8Encoding]::new($false), $true)
            try {
                $original = $reader.ReadToEnd()
                $fileEncoding = $reader.CurrentEncoding
            } finally { $reader.Dispose() }
            $updated = Convert-MigrationPaths $original $OldRoot $destination
            if ($item.Extension -eq '.json') {
                $updated = Convert-EncodedInstallRoot $updated $OldRoot $destination
            }
            if ($updated -ceq $original) { continue }
            Write-Host "Rewrite $path"
            if ($DryRun) { continue }
            $relative = $path.Substring($Root.Length + 1)
            $backup = Join-Path (Join-Path $Journal 'files') $relative
            $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $backup))
            if (![IO.File]::Exists($backup)) { [IO.File]::Copy($path, $backup) }
            Write-SetupFile $path $updated $fileEncoding
            if ([IO.File]::ReadAllText($path) -cne $updated) { throw "Verification failed for $path." }
        }
    }
}

function Get-RootRegistrationPlan([string]$OldRoot, [string[]]$RetiredRoots, [string]$Journal, [string]$Programs, [switch]$DryRun) {
    $shell = New-Object -ComObject WScript.Shell
    $directories = @($Programs, [Environment]::GetFolderPath('DesktopDirectory'),
        [Environment]::GetFolderPath('Startup'), [Environment]::GetFolderPath('CommonPrograms'),
        [Environment]::GetFolderPath('CommonStartup'), [Environment]::GetFolderPath('CommonDesktopDirectory'))
    $sourceRoots = @($OldRoot, $oldVariableRoot)
    if ($oldWslState) { $sourceRoots += @($oldWslState, $oldWslState.Replace('/', '\')) }
    $seen = @{}
    foreach ($directory in $directories) {
        if (!$directory -or !(Test-Path -LiteralPath $directory)) { continue }
        foreach ($file in (Get-ChildItem -LiteralPath $directory -Filter '*.lnk' -File -Recurse -Force)) {
            if ($seen.ContainsKey($file.FullName)) { continue }
            $seen[$file.FullName] = $true
            $link = $shell.CreateShortcut($file.FullName)
            $values = @($link.TargetPath, $link.Arguments, $link.WorkingDirectory, $link.IconLocation)
            $move = Test-InstallReference $values $sourceRoots
            if ($move -or (Test-InstallReference $values $RetiredRoots)) {
                $backup = Join-Path $Journal ([guid]::NewGuid().ToString('N') + '.lnk')
                if (!$DryRun) { [IO.File]::Copy($file.FullName, $backup) }
                @{ kind = 'shortcut'; path = $file.FullName; backup = $backup; relocate = $move }
            }
        }
    }
    foreach ($task in (Get-ScheduledTask)) {
        $values = @($task.Actions | ForEach-Object { $_.Execute; $_.Arguments; $_.WorkingDirectory })
        $move = Test-InstallReference $values $sourceRoots
        if ($move -or (Test-InstallReference $values $RetiredRoots)) {
            if ($task.State -eq 'Running') { throw "Stop scheduled task $($task.TaskPath)$($task.TaskName) before migrating." }
            $backup = Join-Path $Journal ([guid]::NewGuid().ToString('N') + '.xml')
            if (!$DryRun) {
                Write-SetupFile $backup (Export-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName).Replace('encoding="UTF-16"', 'encoding="UTF-8"')
            }
            @{ kind = 'task'; path = $task.TaskPath; name = $task.TaskName; backup = $backup; relocate = $move; enabled = $task.Settings.Enabled }
        }
    }
    foreach ($hive in 'HKCU', 'HKLM') {
        foreach ($base in 'Software', 'Software\WOW6432Node') {
            foreach ($keyName in 'Run', 'RunOnce') {
                $path = "${hive}:\$base\Microsoft\Windows\CurrentVersion\$keyName"
                if (!(Test-Path -LiteralPath $path)) { continue }
                $key = Get-Item -LiteralPath $path
                foreach ($name in $key.GetValueNames()) {
                    $value = $key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                    if ($value -isnot [string]) { continue }
                    $move = Test-InstallReference @($value) $sourceRoots
                    if ($move -or (Test-InstallReference @($value) $RetiredRoots)) {
                        @{ kind = 'run'; path = $path; name = $name; value = $value; valueKind = [string]$key.GetValueKind($name); relocate = $move }
                    }
                }
            }
        }
    }
}

function Update-RootRegistrations($Entries, [string]$OldRoot, [string]$Root) {
    $shell = New-Object -ComObject WScript.Shell
    foreach ($entry in $Entries) {
        switch ($entry.kind) {
            'shortcut' {
                if ($entry.relocate) {
                    $link = $shell.CreateShortcut($entry.path)
                    foreach ($property in 'TargetPath', 'Arguments', 'WorkingDirectory', 'IconLocation') {
                        $previousValue = $link.$property
                        $value = Convert-MigrationPaths $previousValue $OldRoot $Root
                        if ($value -cne $previousValue) { $link.$property = $value }
                    }
                    $link.Save()
                } elseif ([IO.File]::Exists($entry.path)) {
                    [IO.File]::Delete($entry.path)
                }
            }
            'task' {
                $task = Get-ScheduledTask -TaskPath $entry.path -TaskName $entry.name
                if ($task.State -eq 'Running') { throw "Stop scheduled task $($entry.path)$($entry.name) before migrating." }
                if ($entry.relocate) {
                    $changed = $false
                    foreach ($action in $task.Actions) {
                        foreach ($property in 'Execute', 'Arguments', 'WorkingDirectory') {
                            if (!$action.PSObject.Properties[$property] -or !$action.$property) { continue }
                            $value = Convert-MigrationPaths $action.$property $OldRoot $Root
                            if ($value -cne $action.$property) {
                                $action.$property = $value
                                $changed = $true
                            }
                        }
                    }
                    if ($changed) { $null = Set-ScheduledTask -TaskName $entry.name -TaskPath $entry.path -Action $task.Actions }
                } elseif ($task.Settings.Enabled) {
                    $null = $task | Disable-ScheduledTask
                }
            }
            'run' {
                if ($entry.relocate) {
                    $value = Convert-MigrationPaths $entry.value $OldRoot $Root
                    $null = New-ItemProperty -LiteralPath $entry.path -Name $entry.name -Value $value -PropertyType $entry.valueKind -Force
                } elseif ((Get-Item -LiteralPath $entry.path).GetValueNames() -contains $entry.name) {
                    Remove-ItemProperty -LiteralPath $entry.path -Name $entry.name
                }
            }
        }
    }
}

function Move-SelfUpdateRoot([string]$OldRoot, [string]$Root, [string]$Retired) {
    if (![IO.Directory]::Exists($OldRoot)) { return }
    if ([IO.Directory]::Exists($Root)) {
        if ([IO.Directory]::Exists($Retired)) { throw "Both $Root and $Retired exist. Resolve the collision before retrying." }
        [IO.Directory]::Move($Root, $Retired)
    }
    [IO.Directory]::Move($OldRoot, $Root)
}

function Invoke-SelfUpdateRootMigration([string]$Root, [string]$Programs, [switch]$DryRun) {
    $old = Get-SelfUpdateSourceRoot $Root
    $journal = "$Root.root-migration"
    $planPath = Join-Path $journal 'plan.json'
    $done = Join-Path $journal 'complete'
    if ([IO.File]::Exists($done)) {
        Assert-SelfUpdateClosed @($old, $Root)
        if ([IO.Directory]::Exists($old) -or ![IO.File]::Exists((Join-Path $Root 'self-update.json'))) {
            throw "The migrated roots no longer match $journal. Review the migration record before continuing."
        }
        Write-Host "Root migration already completed. Migration record: $journal"
        return $true
    }

    $source = if ([IO.Directory]::Exists($old)) { $old } else { $Root }
    $profilePath = Join-Path $source 'self-update.json'
    if ($source -eq $Root -and ![IO.File]::Exists($planPath)) {
        if ((Test-Path -LiteralPath $Root) -and ![IO.File]::Exists($profilePath) -and
            (Get-ChildItem -LiteralPath $Root -Force | Select-Object -First 1)) {
            throw "$Root already contains another installation and the previous self-update root is missing."
        }
        return $false
    }
    if (![IO.File]::Exists($profilePath) -or
        ![IO.File]::Exists((Join-Path $source 'update-install\state.json'))) {
        throw "Expected a managed self-update installation at $source."
    }
    foreach ($path in $old, $Root) {
        if ((Test-Path -LiteralPath $path) -and
            ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Cannot migrate a redirected install root: $path"
        }
    }
    if ($source -eq $old -and [IO.File]::Exists((Join-Path $Root 'self-update.json'))) {
        throw 'Both roots contain self-update installations. Resolve the collision before retrying.'
    }

    $oldVariableRoot = '%LOCALAPPDATA%\' + (Split-Path -Leaf $old)
    $retiredRoots = @($Root, (Join-Path $env:LOCALAPPDATA 'fuzukue-client'), (Join-Path $env:APPDATA 'fuzukue'),
        '%LOCALAPPDATA%\fuzukue', '%LOCALAPPDATA%\fuzukue-client', '%APPDATA%\fuzukue')
    Assert-SelfUpdateClosed (@($old) + $retiredRoots)
    $installedProfile = [IO.File]::ReadAllText($profilePath) | ConvertFrom-Json
    if ($installedProfile.distro -notmatch '^[A-Za-z0-9._-]+$' -or $installedProfile.user -notmatch '^[A-Za-z0-9._-]+$' -or
        $installedProfile.state -notmatch '^/[A-Za-z0-9/._-]+$' -or $installedProfile.repository -notmatch '^/[A-Za-z0-9/._-]+$') {
        throw "Invalid WSL routing in $profilePath."
    }
    $wslMigration = @('--distribution', $installedProfile.distro, '--user', $installedProfile.user, '--exec', '/usr/bin/bash',
        "$Repository/scripts/migrate-self-update-wsl.sh", $installedProfile.repository, $installedProfile.state,
        $old.Replace('\', '/'), $Root.Replace('\', '/'))
    $oldWslState = "/home/$($installedProfile.user)/.local/state/fuzukue-self-update"
    $newWslState = "/home/$($installedProfile.user)/.local/state/fuzukue"
    if ([IO.File]::Exists($planPath)) {
        $plan = [IO.File]::ReadAllText($planPath) | ConvertFrom-Json
        if (!$plan.wsl -or $plan.source -ne $old -or $plan.destination -ne $Root) {
            throw "Unexpected migration plan at $journal."
        }
        $wslMigration = @($plan.wsl)
    }
    if ($DryRun) {
        if ($source -eq $old) {
            if ([IO.Directory]::Exists($Root)) { Write-Host "Retire $Root to $Root.retired-<timestamp>" }
            Write-Host "Rename $old -> $Root"
        }
        Update-RootFiles $source $old $journal -Destination $Root -DryRun
        $registrations = if ($plan) { $plan.registrations } else { Get-RootRegistrationPlan $old $retiredRoots $journal $Programs -DryRun }
        foreach ($entry in $registrations) {
            $operation = if ($entry.relocate) { 'Rewrite' } else { 'Retire' }
            Write-Host "$operation $($entry.kind) $($entry.path) $($entry.name)"
        }
        & wsl.exe @wslMigration dry-run
        if ($LASTEXITCODE -ne 0) { throw 'WSL reference preview failed.' }
        Write-Host "Save rollback journal $journal"
        return $true
    }
    & wsl.exe @wslMigration check
    if ($LASTEXITCODE -ne 0) { throw 'WSL migration preflight failed. Close Fuzukue and wait for any self-update jobs to finish.' }

    if (!$plan) {
        $null = [IO.Directory]::CreateDirectory($journal)
        $stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffffffZ')
        $plan = @{
            source = $old; destination = $Root; retired = "$Root.retired-$stamp"; stamp = $stamp
            wsl = $wslMigration
            registrations = @(Get-RootRegistrationPlan $old $retiredRoots $journal $Programs)
        }
        Write-SetupFile $planPath (ConvertTo-Json -InputObject $plan -Depth 8)
    }

    Move-SelfUpdateRoot $old $Root $plan.retired
    Update-RootFiles $Root $old $journal
    & wsl.exe @wslMigration apply $plan.stamp
    if ($LASTEXITCODE -ne 0) { throw "WSL path migration failed. Rerun the installer to resume using $journal." }
    Assert-SelfUpdateClosed @($old, $Root)
    Update-RootRegistrations $plan.registrations $old $Root
    Assert-SelfUpdateClosed @($old, $Root)
    $remaining = @(Get-RootRegistrationPlan $old @() $journal $Programs -DryRun)
    if ($remaining.Count) { throw "Legacy registrations remain. Inspect $journal and retry or roll back." }

    if ([IO.Directory]::Exists($old) -or ![IO.File]::Exists((Join-Path $Root 'self-update.json'))) {
        throw "Root verification failed. Use -Rollback with $journal."
    }
    Write-SetupFile $done $plan.stamp
    Write-Host "Fuzukue moved to $Root. Migration record: $journal"
    if ([IO.Directory]::Exists($plan.retired)) { Write-Host "Retired installation: $($plan.retired)" }
    return $true
}
