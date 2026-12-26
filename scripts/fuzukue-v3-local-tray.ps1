#requires -Version 5.1
# The desktop launcher holds a delete-on-close lease per window. Multiple
# windows share one icon. No startup shortcut or WSL polling is necessary.
param(
    [Parameter(Mandatory)][string]$Desk,
    [Parameter(Mandatory)][string]$Server,
    [Parameter(Mandatory)][string]$Data,
    [string]$Snapshot,
    [ValidateRange(0,768)][int]$SnapshotDpi = 0
)
$ErrorActionPreference = 'Stop'
$clients = Join-Path $Desk 'tray'
$homeDir = Join-Path $Desk 'server'
$created = $false
if (!$Snapshot) {
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $key = [BitConverter]::ToString($hash.ComputeHash([Text.Encoding]::UTF8.GetBytes($Desk.ToUpperInvariant())))
    } finally { $hash.Dispose() }
    $mutex = [Threading.Mutex]::new($true, "Local\Fuzukue-v3-tray-$key", [ref]$created)
    if (!$created) { $mutex.Dispose(); return }
}
. (Join-Path $PSScriptRoot 'fuzukue-v3-tray-ui.ps1')
. (Join-Path $PSScriptRoot 'fuzukue-v3-tray-control.ps1')
$tray = [Windows.Forms.NotifyIcon]::new()
$menu = [Windows.Forms.ContextMenuStrip]::new()
$timer = [Windows.Forms.Timer]::new()
$ui = $null
function Stop-FuzukueLocalServer([string]$Platform) {
    $timer.Stop()
    try {
        $control = @{ Platform = $Platform; Server = $Server; ServerHome = $homeDir; Data = $Data }
        if (Request-FuzukueStop $control) {
            $tray.ShowBalloonTip(2500, 'Fuzukue', "$Platform のサーバーは停止しています。", 'Info')
        }
    } finally { $timer.Start() }
}

try {
    $tray.Text = 'Fuzukue  /  サーバー'
    $headline = $menu.Items.Add('Fuzukue  ·  サーバー')
    $null = $menu.Items.Add([Windows.Forms.ToolStripSeparator]::new())
    $winItem = $menu.Items.Add('Windows サーバーを終了…')
    $winItem.add_Click({ Stop-FuzukueLocalServer 'Windows' })
    if ([IO.File]::Exists((Join-Path $Data 'scripts\demo-v3-wsl.sh'))) {
        $wslItem = $menu.Items.Add('WSL サーバーを終了…')
        $wslItem.add_Click({ Stop-FuzukueLocalServer 'WSL' })
    }
    $null = $menu.Items.Add([Windows.Forms.ToolStripSeparator]::new())
    $quit = $menu.Items.Add('トレイだけを閉じる')
    $quit.add_Click({ [Windows.Forms.Application]::ExitThread() })
    $ui = New-FuzukueTrayUi -Tray $tray -Menu $menu -Headline $headline
    $ui.Refresh('#0F7966')
    if ($Snapshot) {
        $ui.Snapshot($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Snapshot), $SnapshotDpi)
        return
    }
    $tray.Visible = $true
    $timer.Interval = 2000
    $timer.add_Tick({
        $ui.Refresh('#0F7966')
        if (![IO.Directory]::Exists($clients) -or ![IO.Directory]::GetFiles($clients, '*.active').Length) {
            [Windows.Forms.Application]::ExitThread()
        }
    })
    $timer.Start()
    [Windows.Forms.Application]::Run()
} finally {
    $timer.Dispose()
    $tray.Visible = $false
    if ($ui) { $ui.Dispose() }
    $tray.Dispose()
    $menu.Dispose()
    if ($created) { $mutex.ReleaseMutex(); $mutex.Dispose() }
}
