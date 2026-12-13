$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$env:TEMP = Join-Path $root 'tmp'
$env:TMP = $env:TEMP
$env:CODEX_USAGE_SETTINGS_PATH = Join-Path $root 'data\settings.json'
$env:CODEX_USAGE_PREFER_PRIMARY = '1'
$env:CODEX_USAGE_WEATHER_GAP_DIP = '0'
$env:CODEX_USAGE_SECONDARY_GAP_DIP = '0'
# Requests read the current Windows proxy each time, so VPN restarts and
# switching between clients do not retain an obsolete inherited proxy port.
Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -ArgumentList @('-NoProfile','-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-File', ('"' + (Join-Path $root 'Watch-Panels.ps1') + '"')) -WorkingDirectory $root -WindowStyle Hidden
