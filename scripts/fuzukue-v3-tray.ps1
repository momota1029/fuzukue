#requires -Version 5.1
# Run in the interactive Windows session. The existing, trusted desk launcher
# starts the mTLS server with -ServerOnly and opens the client without it.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Launcher,
    [Parameter(Mandatory)][ipaddress]$Address,
    [ValidateRange(1,65535)][int]$Port = 39741,
    [Parameter(Mandatory)][ipaddress]$PeerAddress,
    [Parameter(Mandatory)][ValidatePattern('^[\w.-]+$')][string]$PeerName,
    [string]$Snapshot,
    [switch]$Install,
    [ValidateRange(0,768)][int]$SnapshotDpi = 0
)
$ErrorActionPreference = 'Stop'
$Launcher = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Launcher)
$dir = Split-Path -Parent $Launcher
$uiScript = Join-Path $PSScriptRoot 'fuzukue-v3-tray-ui.ps1'
if (!(Test-Path -LiteralPath $uiScript -PathType Leaf)) { throw "Missing tray UI: $uiScript" }
$controlScript = Join-Path $PSScriptRoot 'fuzukue-v3-tray-control.ps1'
if (!(Test-Path -LiteralPath $controlScript -PathType Leaf)) { throw "Missing tray control: $controlScript" }
if ($SnapshotDpi -and (!$Snapshot -or $SnapshotDpi -lt 96)) {
    throw 'Use -SnapshotDpi 96..768 with -Snapshot.'
}
if ($Install) {
    if ($Snapshot) { throw 'Choose either -Install or -Snapshot.' }
    if (!(Test-Path -LiteralPath $Launcher -PathType Leaf)) { throw "Missing launcher: $Launcher" }
    $startup = [Environment]::GetFolderPath('Startup')
    $path = Join-Path $startup 'Fuzukue v3 Server.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($path)
    $shortcut.TargetPath = Join-Path $PSHOME 'powershell.exe'
    $shortcut.Arguments = ('-NoProfile -NonInteractive -STA -WindowStyle Hidden -File "{0}" -Launcher "{1}" -Address {2} -Port {3} -PeerAddress {4} -PeerName "{5}"' -f
        $PSCommandPath, $Launcher, $Address, $Port, $PeerAddress, $PeerName)
    $shortcut.Description = "Fuzukue v3  /  $env:COMPUTERNAME"
    $shortcut.WorkingDirectory = $dir
    $shortcut.WindowStyle = 7
    $shortcut.Save()
    Start-Process -FilePath $path
    return
}
. $uiScript
. $controlScript
$paused = $false

$endpoint = '{0}:{1}' -f $Address, $Port
$server = Join-Path $env:LOCALAPPDATA 'Programs\Fuzukue-v3\data\target\release\fuzukue-v3-server.exe'
$desk = Join-Path $env:LOCALAPPDATA 'Fuzukue-v3\desk\server'
$tls = Join-Path $dir 'identity\server'
$statusFile = Join-Path $dir 'tray-status.txt'
$errorFile = Join-Path $dir 'tray-start.err'
$title = "Fuzukue  /  $env:COMPUTERNAME"
$starting = $null
$nextTry = [datetime]::MinValue
$lastStatus = ''

function Get-ShareState {
    if (!(Test-Path -LiteralPath $Launcher -PathType Leaf)) { return 'Missing' }
    $interfaces = [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()
    $online = $interfaces | Where-Object {
        $_.OperationalStatus -eq 'Up' -and $_.GetIPProperties().UnicastAddresses.Address -contains $Address
    }
    if (!$online) { return 'Network' }

    $tcp = Get-CimInstance -Namespace root/StandardCimv2 -ClassName MSFT_NetTCPConnection -Filter "LocalPort=$Port"
    # MIB_TCP_STATE_LISTEN = 2, MIB_TCP_STATE_ESTAB = 5.
    $listener = $tcp | Where-Object { $_.State -eq 2 -and $_.LocalAddress -eq $Address.IPAddressToString }
    $processes = Get-CimInstance Win32_Process -Filter "Name='fuzukue-v3-server.exe'"
    $owners = $processes | Where-Object {
        $_.CommandLine -and $_.CommandLine.Contains(('"{0}"' -f $desk))
    }
    if ($listener) {
        $owner = $owners | Where-Object {
            $_.ProcessId -eq $listener.OwningProcess -and $_.ExecutablePath -eq $server -and
            $_.CommandLine.Contains(('--tls "{0}"' -f $tls)) -and $_.CommandLine.Contains("--listen $endpoint")
        }
        if (!$owner) { return 'Conflict' }
        $connected = $tcp | Where-Object {
            $_.State -eq 5 -and $_.OwningProcess -eq $owner.ProcessId -and
            $_.LocalAddress -eq $Address.IPAddressToString -and $_.RemoteAddress -eq $PeerAddress.IPAddressToString
        }
        if ($connected) { return 'Connected' }
        return 'Ready'
    }
    if ($tcp | Where-Object { $_.State -eq 2 -and $_.LocalAddress -in '0.0.0.0','::' }) { return 'Conflict' }
    if ($starting -and !$starting.HasExited) { return 'Starting' }
    if ($owners) { return 'Busy' }
    return 'Stopped'
}

function Start-ShareLauncher([switch]$ServerOnly) {
    $arguments = '-NoProfile -NonInteractive -WindowStyle Hidden -File "{0}"' -f $Launcher
    $options = @{ WorkingDirectory = $dir; WindowStyle = 'Hidden' }
    if ($ServerOnly) {
        $arguments += ' -ServerOnly'
        $options.RedirectStandardError = $errorFile
        $options.PassThru = $true
    }
    Start-Process -FilePath "$PSHOME\powershell.exe" -ArgumentList $arguments @options
}

function Update-Share {
    try {
        $state = Get-ShareState
        if ($state -eq 'Stopped' -and !$script:paused -and !$Snapshot -and [datetime]::UtcNow -ge $script:nextTry) {
            $script:nextTry = [datetime]::UtcNow.AddSeconds(30)
            if ($script:starting) { $script:starting.Dispose() }
            $script:starting = Start-ShareLauncher -ServerOnly
            $state = 'Starting'
        }
    } catch {
        $state = 'Error'
    }
    $ready = $state -in 'Ready','Connected'
    $text = switch ($state) {
        Connected { '共有中' }
        Ready     { '待受中' }
        Starting  { '起動中' }
        Network   { 'Tailscale の接続待ち' }
        Busy      { '同じ保存先を別のサーバーが使用中' }
        Conflict  { 'ポートを別のプロセスが使用中' }
        Missing   { '起動スクリプトが見つかりません' }
        Stopped   { if ($script:paused) { '停止中' } else { '停止中・自動再試行待ち' } }
        Error     { '状態を確認できません' }
    }
    $peer = if ($state -eq 'Connected') { 'TCP 接続あり' } elseif ($ready) { '未接続' } else { '確認待ち' }
    $headline.Text = "$title   ·   $text"
    $peerItem.Text = "$PeerName   ·   $peer"
    $stopWin.Enabled = $ready
    $openItem.Enabled = $ready
    $retryItem.Enabled = !$ready -and $state -ne 'Starting'
    $color = if ($state -eq 'Connected') { '#1367AE' } elseif ($ready) { '#0F7966' } elseif ($state -in 'Network','Starting') { '#AC6800' } else { '#BA3737' }
    $ui.Refresh($color)
    $tip = "Fuzukue $env:COMPUTERNAME  $text  /  $PeerName $peer"
    $tray.Text = $tip.Substring(0, [Math]::Min(63, $tip.Length))
    if (!$Snapshot -and $script:lastStatus -ne $tip) {
        $script:lastStatus = $tip
        try { [IO.File]::WriteAllText($statusFile, "$(Get-Date -Format s)  $tip  $endpoint") } catch {}
    }
}

function Stop-FuzukueShare([string]$Platform) {
    $timer.Stop()
    try {
        $data = Join-Path $env:LOCALAPPDATA 'Programs\Fuzukue-v3\data'
        $control = @{ Platform = $Platform; Server = $server; ServerHome = $desk; Data = $data }
        if (Request-FuzukueStop $control) {
            if ($Platform -eq 'Windows') { $script:paused = $true }
            $tray.ShowBalloonTip(2500, $title, "$Platform のサーバーは停止しています。", 'Info')
        }
    } finally {
        Update-Share
        $timer.Start()
    }
}

function Open-ShareClient {
    if (!$openItem.Enabled) { return }
    try { Start-ShareLauncher } catch {
        $tray.ShowBalloonTip(5000, $title, 'クライアントを開けません。起動設定を確認してください。', 'Warning')
    }
}

$created = $false
if (!$Snapshot) {
    $mutex = [Threading.Mutex]::new($true, "Local\Fuzukue-v3-share-$endpoint", [ref]$created)
    if (!$created) { $mutex.Dispose(); return }
}
$tray = [Windows.Forms.NotifyIcon]::new()
$menu = [Windows.Forms.ContextMenuStrip]::new()
$timer = [Windows.Forms.Timer]::new()
$ui = $null
try {
    $headline = $menu.Items.Add($title)
    $peerItem = $menu.Items.Add($PeerName)
    $addressItem = $menu.Items.Add($endpoint)
    $addressItem.ToolTipText = 'クリックして接続先をコピー'
    $addressItem.add_Click({ [Windows.Forms.Clipboard]::SetText($endpoint) })
    $null = $menu.Items.Add([Windows.Forms.ToolStripSeparator]::new())
    $openItem = $menu.Items.Add('Fuzukue を開く')
    $openItem.add_Click({ Open-ShareClient })
    $retryItem = $menu.Items.Add('共有の開始を再試行')
    $retryItem.add_Click({ $script:paused = $false; $script:nextTry = [datetime]::MinValue; Update-Share })
    $logs = $menu.Items.Add('ログのフォルダーを開く')
    $logs.add_Click({ Start-Process -FilePath "$env:WINDIR\explorer.exe" -ArgumentList ('"{0}"' -f $dir) })
    $null = $menu.Items.Add([Windows.Forms.ToolStripSeparator]::new())
    $stopWin = $menu.Items.Add('Windows サーバーを終了…')
    $stopWin.add_Click({ Stop-FuzukueShare 'Windows' })
    $stopWsl = $menu.Items.Add('WSL サーバーを終了…')
    $stopWsl.add_Click({ Stop-FuzukueShare 'WSL' })
    $null = $menu.Items.Add([Windows.Forms.ToolStripSeparator]::new())
    $quit = $menu.Items.Add('トレイを終了（サーバーは継続）')
    $quit.add_Click({ [Windows.Forms.Application]::ExitThread() })
    $ui = New-FuzukueTrayUi -Tray $tray -Menu $menu -Headline $headline
    $tray.add_DoubleClick({ Open-ShareClient })
    Update-Share
    if ($Snapshot) {
        # Render only this menu. Do not start the server or capture the desktop.
        $path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Snapshot)
        $ui.Snapshot($path, $SnapshotDpi)
        $tray.Text
        return
    }
    $tray.Visible = $true
    $timer.Interval = 5000
    $timer.add_Tick({ Update-Share })
    $timer.Start()
    [Windows.Forms.Application]::Run()
} finally {
    $timer.Dispose()
    $tray.Visible = $false
    if ($ui) { $ui.Dispose() }
    $tray.Dispose()
    $menu.Dispose()
    if ($starting) { $starting.Dispose() }
    if ($created) { $mutex.ReleaseMutex(); $mutex.Dispose() }
}
