param(
    [Parameter(Mandatory = $true)][string]$OutputPath,
    [string]$ProcessName = 'profile_denoise'
)

# Run in a second terminal while benchmarks execute sequentially. GPU memory
# is the whole device (including desktop applications), not a per-process value.
$taskMisses = 0
while ($taskMisses -lt 4) {
    $taskProcesses = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue
    if (-not $taskProcesses) {
        $taskMisses++
        Start-Sleep -Seconds 5
        continue
    }
    $taskMisses = 0
    $taskGpu = $null
    $taskSmi = Join-Path $env:WINDIR 'System32/nvidia-smi.exe'
    if (Test-Path -LiteralPath $taskSmi) {
        $taskStart = [System.Diagnostics.ProcessStartInfo]::new($taskSmi)
        $taskStart.Arguments = '--query-gpu=utilization.gpu,memory.used,power.draw,temperature.gpu --format=csv,noheader,nounits'
        $taskStart.UseShellExecute = $false
        $taskStart.CreateNoWindow = $true
        $taskStart.RedirectStandardOutput = $true
        $taskChild = [System.Diagnostics.Process]::Start($taskStart)
        $taskGpu = $taskChild.StandardOutput.ReadToEnd().Trim()
        $taskChild.WaitForExit()
        $taskChild.Dispose()
    }
    foreach ($taskItem in $taskProcesses) {
        $taskCommand = (Get-CimInstance Win32_Process -Filter "ProcessId=$($taskItem.Id)" -ErrorAction SilentlyContinue).CommandLine
        @{
            time = (Get-Date).ToUniversalTime().ToString('o')
            pid = $taskItem.Id; command = $taskCommand
            working_set = $taskItem.WorkingSet64
            peak_working_set = $taskItem.PeakWorkingSet64
            private_bytes = $taskItem.PrivateMemorySize64
            cpu_seconds = $taskItem.CPU
            gpu = $taskGpu
        } | ConvertTo-Json -Compress | Add-Content -LiteralPath $OutputPath
    }
    Start-Sleep -Seconds 5
}

