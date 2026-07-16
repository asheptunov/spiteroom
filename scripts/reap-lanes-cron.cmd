@echo off
REM Wrapper invoked by Windows Task Scheduler to run the daily RPE lane cleanup.
REM Runs the reaper via Git Bash as a login shell so gh/git PATH + keyring auth resolve.
"C:\Program Files\Git\usr\bin\bash.exe" -lc "/c/Users/andri/Documents/RawPhotoEditor/scripts/reap-lanes.sh"
