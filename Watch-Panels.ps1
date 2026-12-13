$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$mutex = New-Object System.Threading.Mutex($false, 'Local\CodexUsagePanelSupervisor')
$owned = $false
try {
    try { $owned = $mutex.WaitOne(0) } catch [System.Threading.AbandonedMutexException] { $owned = $true }
    if (-not $owned) { return }
    $env:CODEX_USAGE_SUPERVISED = '1'
    $env:CODEX_USAGE_RELAUNCH = '1'
    $log = Join-Path $root 'tmp\supervisor.log'
    $exe = Join-Path $root 'bin\codex-usage.exe'
    function Write-RecoveryLog([string]$message) {
        if ((Test-Path $log) -and (Get-Item $log).Length -gt 262144) {
            Move-Item -LiteralPath $log -Destination ($log + '.previous') -Force
        }
        Add-Content -LiteralPath $log -Value (('[{0:O}] ' -f (Get-Date)) + $message)
    }
    Write-RecoveryLog "supervisor started pid=$PID"
    $failures = 0
    while ($true) {
        $started = Get-Date
        try {
            $child = Start-Process -FilePath $exe -ArgumentList '--diagnose' -WorkingDirectory $root -WindowStyle Hidden -PassThru
            $null = $child.Handle
            Write-RecoveryLog "panel started pid=$($child.Id)"
            $child.WaitForExit()
            $code = $child.ExitCode
            Write-RecoveryLog "panel exited code=$code"
            # A normal exit includes the user's tray Exit command and Windows logoff.
            if ($code -eq 0) { break }
        } catch {
            Write-RecoveryLog "launch/wait failed: $($_.Exception.Message)"
        }
        if (((Get-Date) - $started).TotalSeconds -ge 60) { $failures = 0 }
        $failures++
        $delay = [Math]::Min(30, 2 * $failures)
        Write-RecoveryLog "retry in $delay seconds"
        Start-Sleep -Seconds $delay
    }
    Write-RecoveryLog 'supervisor stopped after normal exit'
} finally {
    if ($owned) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
