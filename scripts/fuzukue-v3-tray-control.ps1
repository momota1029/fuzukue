#requires -Version 5.1
# Dot-source from either notification icon. No keys, network requests, process
# names or PIDs are needed. Only the local lock owner can accept a stop request.
function Get-FuzukueRunningDistribution {
    $wsl = Join-Path $env:SystemRoot 'System32\wsl.exe'
    if (![IO.File]::Exists($wsl)) { return }
    $root = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss'
    $id = (Get-ItemProperty -LiteralPath $root -ErrorAction SilentlyContinue).DefaultDistribution
    if (!$id) { return }
    $name = (Get-ItemProperty -LiteralPath (Join-Path $root $id)).DistributionName
    if (!$name -or $name.Contains('"')) { return }
    # Windows PowerShell decodes wsl.exe's UTF-16 output as console text.
    # This list does not boot a distribution just to check its status.
    $running = & $wsl --list --running --quiet 2>$null
    if ($LASTEXITCODE) { return }
    foreach ($line in $running) {
        if ($line.Replace([string][char]0, '').Trim() -eq $name) { return $name }
    }
}

function Invoke-FuzukueControl {
    param(
        [Parameter(Mandatory)][ValidateSet('Windows','WSL')][string]$Platform,
        [Parameter(Mandatory)][string]$Server,
        [Parameter(Mandatory)][string]$ServerHome,
        [Parameter(Mandatory)][string]$Data,
        [ValidatePattern('^[a-f0-9]{32}$')][string]$Session
    )
    $op = if ($Session) { "--stop-session $Session" } else { '--session-status' }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    if ($Platform -eq 'Windows') {
        if (!$Session -and ![IO.File]::Exists((Join-Path $ServerHome 'server.lock'))) { return 'STOPPED' }
        if ($ServerHome.Contains('"')) { throw 'Invalid server directory.' }
        $start.FileName = $Server
        $start.Arguments = '{0} --home "{1}"' -f $op, $ServerHome.TrimEnd('\','/')
    } else {
        if (![IO.File]::Exists((Join-Path $Data 'scripts\demo-v3-wsl.sh'))) { return 'UNAVAILABLE' }
        $distribution = Get-FuzukueRunningDistribution
        if (!$distribution) { return 'STOPPED' }
        $start.FileName = Join-Path $env:SystemRoot 'System32\wsl.exe'
        $start.WorkingDirectory = $Data
        $start.Arguments = '--exec /bin/bash scripts/demo-v3-wsl.sh {0}' -f $op
    }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(15000) -or $process.ExitCode -ne 0 -or !$output.Wait(1000)) { return 'UNAVAILABLE' }
        $line = $output.Result.Trim()
        if ($line -cmatch '^(STOPPED|STALE|BUSY|UNAVAILABLE|(DESKTOP|SHARED) [0-9a-f]{32})$') { return $line }
        return 'UNAVAILABLE'
    } finally { $process.Dispose() }
}

function Request-FuzukueStop {
    param([hashtable]$Control)
    $name = $Control.Platform
    $title = "Fuzukue  /  $name"
    try {
        $state = Invoke-FuzukueControl @Control
        if ($state -eq 'STOPPED') {
            $null = [Windows.Forms.MessageBox]::Show("$name のサーバーは停止しています。", $title)
            return $true
        }
        if ($state -cmatch '^(DESKTOP|SHARED) ([a-f0-9]{32})$') {
            $sessionId = $Matches[2]
            $who = if ($Matches[1] -eq 'SHARED') { 'ほかの端末を含むすべての接続' } else { '開いている画面の接続' }
            $message = "$name のサーバーを終了しますか？`n$who が切れます。原稿を保存してから終了してください。"
            $answer = [Windows.Forms.MessageBox]::Show($message, $title, 'YesNo', 'Warning', 'Button2')
            if ($answer -ne 'Yes') { return $false }
            $state = Invoke-FuzukueControl @Control -Session $sessionId
            if ($state -eq 'STOPPED') { return $true }
        }
    } catch { $state = 'UNAVAILABLE' }
    $message = switch ($state) {
        BUSY { '作業中のため終了しませんでした。保存や処理が終わってからもう一度選んでください。' }
        STALE { '確認中にサーバーが切り替わりました。新しいサーバーは終了していません。' }
        default { '終了を確認できません。サーバーの状態とバージョンを確認してください。' }
    }
    $null = [Windows.Forms.MessageBox]::Show($message, $title, 'OK', 'Information')
    return $false
}
