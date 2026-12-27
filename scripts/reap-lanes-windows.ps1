[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet("install", "status", "uninstall", "run", "dry-run")]
    [string]$Command = "status"
)

$ErrorActionPreference = "Stop"
$TaskName = "RPE Lane Cleanup"
$Repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$Bash = "C:\Program Files\Git\usr\bin\bash.exe"
$Cygpath = "C:\Program Files\Git\usr\bin\cygpath.exe"

function Invoke-Reaper {
    param([switch]$DryRun)

    foreach ($tool in @($Bash, $Cygpath)) {
        if (-not (Test-Path -LiteralPath $tool -PathType Leaf)) {
            throw "Git for Windows tool is missing: $tool"
        }
    }

    $repoUnix = (& $Cygpath -u $Repo).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $repoUnix) {
        throw "cannot convert repository path for Git Bash: $Repo"
    }

    $env:RPE_REPO = $repoUnix
    try {
        $script = "$repoUnix/scripts/reap-lanes.sh"
        if ($DryRun) {
            & $Bash -l $script --dry-run | Out-Host
        } else {
            & $Bash -l $script | Out-Host
        }
        $code = $LASTEXITCODE
        return $code
    } finally {
        Remove-Item Env:RPE_REPO -ErrorAction SilentlyContinue
    }
}

function Get-OwnedTask {
    Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
}

switch ($Command) {
    "run" {
        $code = Invoke-Reaper
        exit $code
    }
    "dry-run" {
        $code = Invoke-Reaper -DryRun
        exit $code
    }
    "install" {
        $code = Invoke-Reaper -DryRun
        if ($code -ne 0) {
            throw "interactive dry-run preflight failed with exit code $code"
        }

        $now = Get-Date
        $at = Get-Date -Hour $now.Hour -Minute 47 -Second 0
        if ($at -le $now) {
            $at = $at.AddHours(1)
        }

        $hiddenPyw = Join-Path $PSScriptRoot "reap-lanes-hidden.pyw"
        $pythonw = Get-Command pythonw.exe -All -ErrorAction SilentlyContinue |
            Where-Object { $_.Source -and $_.Source -notlike "*WindowsApps*" } |
            Select-Object -First 1 -ExpandProperty Source

        if ($pythonw -and (Test-Path -LiteralPath $hiddenPyw -PathType Leaf)) {
            $quotedPyw = [char]34 + $hiddenPyw + [char]34
            $action = New-ScheduledTaskAction -Execute $pythonw -Argument $quotedPyw
            $modeNote = "GUI-subsystem pythonw.exe (no console window)"
        } else {
            $powerShell = Join-Path $PSHOME "powershell.exe"
            $quotedScript = [char]34 + $PSCommandPath + [char]34
            $arguments = "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File $quotedScript run"
            $action = New-ScheduledTaskAction -Execute $powerShell -Argument $arguments
            $modeNote = "hidden-window PowerShell fallback"
        }
        $trigger = New-ScheduledTaskTrigger -Once -At $at -RepetitionInterval (New-TimeSpan -Hours 1) -RepetitionDuration (New-TimeSpan -Days 3650)
        $principal = New-ScheduledTaskPrincipal -UserId ([Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Limited
        $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -MultipleInstances IgnoreNew -ExecutionTimeLimit (New-TimeSpan -Minutes 30) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries

        Register-ScheduledTask -TaskName $TaskName -Description "Safely reap completed RPE lanes hourly at :47 without opening a console window" -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
        Write-Output "installed hourly task at minute :47 via $modeNote"
        exit 0
    }
    "status" {
        $task = Get-OwnedTask
        if ($null -eq $task) {
            Write-Output "task is not installed"
            exit 1
        }
        $info = Get-ScheduledTaskInfo -TaskName $TaskName
        [pscustomobject]@{
            State = [string]$task.State
            LastTaskResult = [int64]$info.LastTaskResult
            LastRunTime = $info.LastRunTime
            NextRunTime = $info.NextRunTime
            HiddenWindow = ($task.Actions.Execute -match 'pythonw\.exe$') -or ($task.Actions.Arguments -match '(^| )-WindowStyle Hidden( |$)')
        }
        exit 0
    }
    "uninstall" {
        if ($null -ne (Get-OwnedTask)) {
            Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
            Write-Output "removed RPE Lane Cleanup task; logs preserved"
        } else {
            Write-Output "task already absent; logs preserved"
        }
        exit 0
    }
}
