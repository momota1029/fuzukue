@echo off
setlocal
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -File "%~dp0data\scripts\fuzukue-v3.ps1" Start -WithWsl -Yulang "%~dp0data" -Fonts "%~dp0data\fonts"
if errorlevel 1 (
    echo Could not start or finish Fuzukue. See the error above.
    pause
    exit /b 1
)
