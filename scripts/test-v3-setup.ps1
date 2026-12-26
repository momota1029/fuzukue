#requires -Version 5.1
# Run with 64-bit Windows PowerShell -NoProfile -STA. Loading the assembly
# lets us test the real UI and installer separately without running Main.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [ValidateNotNullOrEmpty()][string]$Snapshot
)

$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess -or [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'Run this test with 64-bit Windows PowerShell -STA.'
}
$Setup = (Resolve-Path -LiteralPath $Setup).ProviderPath
Add-Type -AssemblyName PresentationFramework, WindowsBase, PresentationCore
$null = [Reflection.Assembly]::LoadFrom($Setup)

function Test-SetupWindow([string]$Language, [string]$Directory) {
    $window = [FuzukueSetup.Installer]::Window($Language, $null)
    try {
        $root = $window.Content
        if ($window.IsVisible -or $root.Width -ne 510) { throw "Unexpected setup window ($Language)" }
        $root.Measure([Windows.Size]::new($root.Width, [double]::PositiveInfinity))
        $height = [int][Math]::Ceiling($root.DesiredSize.Height)
        if ($height -le 0) { throw "Empty setup layout ($Language)" }
        $root.Arrange([Windows.Rect]::new(0, 0, $root.Width, $height))
        $root.UpdateLayout()
        foreach ($name in 'Primary', 'Launch', 'Terminal', 'TitleText') {
            $control = [Windows.LogicalTreeHelper]::FindLogicalNode($root, $name)
            if (!$control -or $control.ActualWidth -le 0 -or $control.ActualHeight -le 0) {
                throw "Missing or empty $name control ($Language)"
            }
        }
        if (!$Directory) { return }

        # Layout is in DIPs. Scale both the bitmap dimensions and its DPI
        # so WPF rasterizes the same controls at each display scale.
        $scales = if ($Language -eq 'ja') { 1, 2 } else { 1 }
        foreach ($scale in $scales) {
            $bitmap = [Windows.Media.Imaging.RenderTargetBitmap]::new(
                [int]($root.Width * $scale), ($height * $scale), (96 * $scale), (96 * $scale),
                [Windows.Media.PixelFormats]::Pbgra32)
            $bitmap.Render($root)
            $encoder = [Windows.Media.Imaging.PngBitmapEncoder]::new()
            $encoder.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bitmap))
            $path = Join-Path $Directory ('setup-{0}-{1}.png' -f $Language, ($scale * 100))
            $stream = [IO.File]::Create($path)
            try { $encoder.Save($stream) } finally { $stream.Dispose() }
            Write-Output $path
        }
    } finally {
        $window.Close()
    }
}

if ($PSBoundParameters.ContainsKey('Snapshot')) {
    $output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Snapshot)
    $null = [IO.Directory]::CreateDirectory($output)
    # Show a clean install and omit the operator's profile name from screenshots.
    $previous = $env:LOCALAPPDATA
    try {
        $env:LOCALAPPDATA = 'C:\Users\Example\AppData\Local'
        Test-SetupWindow 'ja' $output
        Test-SetupWindow 'en' $output
    } finally { $env:LOCALAPPDATA = $previous }
    return
}

function Assert-SetupInstallation {
    foreach ($name in 'Start.exe', 'fuzukue.cmd', '.fuzukue-v3.manifest',
            'data\scripts\fuzukue-v3.ps1', 'data\target\release\fuzukue-v3-server.exe') {
        $file = [IO.FileInfo]::new((Join-Path $install $name))
        if (!$file.Exists -or !$file.Length) { throw "Missing installation file: $name" }
    }
    $shortcut = Join-Path $menu 'Fuzukue v3.lnk'
    if (![IO.File]::Exists($shortcut)) { throw 'Missing Start menu shortcut' }
    $link = $shell.CreateShortcut($shortcut)
    if ($link.TargetPath -ne $entry -or $link.Arguments -or $link.WorkingDirectory -ne $install) {
        throw 'Unexpected Start menu target'
    }
    if ([IO.File]::ReadAllText($marker) -cne $sentinel) { throw 'Desk contents changed' }
    if ([IO.Directory]::Exists((Join-Path $desk 'server'))) { throw 'Setup started a server' }
    if ($env:Path -cne $safePath) { throw 'Setup changed PATH despite addPath=false' }
}

# Use a unique directory, including a space to exercise shell quoting.
$base = Join-Path ([IO.Path]::GetTempPath()) ('Fz setup ' + [Guid]::NewGuid().ToString('N'))
$old = @{}
foreach ($name in 'LOCALAPPDATA', 'TEMP', 'TMP', 'Path') {
    $old[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}
$null = New-Item -ItemType Directory -Path $base
try {
    $env:LOCALAPPDATA = [IO.Directory]::CreateDirectory((Join-Path $base 'local')).FullName
    $env:TEMP = [IO.Directory]::CreateDirectory((Join-Path $base 'temp')).FullName
    $env:TMP = $env:TEMP
    $safePath = "$env:SystemRoot\System32;$env:SystemRoot\System32\WindowsPowerShell\v1.0;$env:SystemRoot"
    $env:Path = $safePath
    $menu = [IO.Directory]::CreateDirectory((Join-Path $base 'menu')).FullName
    $desk = [IO.Directory]::CreateDirectory((Join-Path $env:LOCALAPPDATA 'Fuzukue-v3\desk')).FullName
    $marker = Join-Path $desk 'keep.txt'
    $sentinel = [Guid]::NewGuid().ToString('N')
    [IO.File]::WriteAllText($marker, $sentinel)
    $install = Join-Path $env:LOCALAPPDATA 'Programs\Fuzukue-v3'
    $entry = Join-Path $install 'Start.exe'
    $manifest = Join-Path $install '.fuzukue-v3.manifest'
    $shell = New-Object -ComObject WScript.Shell

    Test-SetupWindow 'ja' ''
    Test-SetupWindow 'en' ''
    # Drive the actual primary button under a dispatcher without making
    # the wizard visible or opening the app. Redirect the Start menu too.
    $wizard = [FuzukueSetup.Installer]::Window('en', $menu)
    $primary = $wizard.FindName('Primary')
    if ($primary.Content -cne 'Install' -or $wizard.FindName('Terminal').IsChecked) {
        throw 'Unexpected first-run defaults'
    }
    $wizard.FindName('Launch').IsChecked = $false
    $dispatcher = $wizard.Dispatcher
    $frame = [Windows.Threading.DispatcherFrame]::new()
    $timer = [Windows.Threading.DispatcherTimer]::new()
    $timer.Interval = [TimeSpan]::FromMilliseconds(100)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $timer.add_Tick({
        if ($primary.IsEnabled -or $clock.Elapsed.TotalMinutes -gt 3) { $frame.Continue = $false }
    })
    try {
        $null = $dispatcher.BeginInvoke([Action] {
            $primary.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
            $timer.Start()
        })
        [Windows.Threading.Dispatcher]::PushFrame($frame)
        if ($primary.Content -cne 'Close') { throw "Setup failed: $($wizard.FindName('Description').Text)" }
    } finally {
        $timer.Stop()
        $wizard.Close()
    }
    Assert-SetupInstallation
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $entry).Hash

    # A personal file must block replacement and survive the failure.
    $personal = Join-Path $install 'personal.txt'
    [IO.File]::WriteAllText($personal, $sentinel)
    $refused = $false
    try { [FuzukueSetup.Installer]::Install($false, $menu, $null) }
    catch { $refused = $true }
    if (!$refused -or [IO.File]::ReadAllText($personal) -cne $sentinel) {
        throw 'Setup did not protect the modified installation'
    }
    Assert-SetupInstallation
    [IO.File]::Delete($personal)

    # Reinstall over a valid older manifest with a different sort order.
    $original = [IO.File]::ReadAllText($manifest)
    $lines = [IO.File]::ReadAllLines($manifest)
    [Array]::Reverse($lines, 1, $lines.Length - 1)
    [IO.File]::WriteAllText($manifest, ($lines -join "`n"))
    [FuzukueSetup.Installer]::Install($false, $menu, $null)
    Assert-SetupInstallation
    if ([IO.File]::ReadAllText($manifest) -cne $original -or
            (Get-FileHash -Algorithm SHA256 -LiteralPath $entry).Hash -cne $hash) {
        throw 'Update did not restore the packaged installation'
    }
    Write-Output 'Windows setup: layout, fresh install, modified-file protection and update passed'
} finally {
    foreach ($name in $old.Keys) {
        [Environment]::SetEnvironmentVariable($name, $old[$name], 'Process')
    }
    [IO.Directory]::Delete($base, $true)
}
