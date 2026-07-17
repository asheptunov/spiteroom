@echo off
setlocal
REM Repository-relative wrapper for the hourly :47 Windows Task Scheduler job.
set "RPE_REPO_WIN=%~dp0.."
"C:\Program Files\Git\usr\bin\bash.exe" -lc "RPE_REPO=\"$(cygpath -u \"$RPE_REPO_WIN\")\"; export RPE_REPO; /bin/bash \"$RPE_REPO/scripts/reap-lanes.sh\""
