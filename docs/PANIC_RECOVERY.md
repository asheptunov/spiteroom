# Panic recovery

Spiteroom writes a bounded structured panic log when Rust unwinds through
the installed GUI. On the next successful launch, the app discovers pending
logs on a background worker and shows a small non-modal notice. Nothing is sent
until the user opens Review, sees the exact outgoing fields, and chooses
**Send crash report**. That deliberate send action records report consent.

The v1 Intake submission contains the crashed app version and full build SHA,
platform, architecture, a privacy-redacted panic message and location, and the
consent time. `backtrace_attached` is always false and `attachments` is empty.
The full local backtrace remains in app data.

Dismiss keeps the local log with a `.dismissed` suffix. Delete removes it. A
verified Intake receipt changes the suffix to `.sent`. Until then, the exact
submission ID and request are retained in the bounded Intake spool and retried
after restarts. The server may answer `duplicate` after an ambiguous attempt;
that verified receipt completes the same original report.

This flow covers Rust panics only. It does not claim coverage for native access
violations, aborts, GPU or driver exits, operating-system termination, hangs, or
power loss.

## Losing the graphics device

New UI draws with wgpu. A driver update or fault can take its device away, and
egui then panics while drawing. That panic is written to `app.log` without a
crash report. Spiteroom saves the unfinished edit, closes, and opens the same
catalog in a new window with a message. If the device is lost again within 60
seconds of reopening, a dialog explains the problem and Spiteroom closes. See
`crates/rpe-gui/src/graphics_loss.rs`.

A driver that stops answering without giving up the device cannot be recovered
from inside the app. The window freezes until the driver answers or resets. A
start during that time shows no window until then, and opens by itself after.

## Hosted Windows packaged-app QA

This slice enables the recovery notice on Windows and is verified on Windows
x86_64. macOS packaging and interaction remain out of scope until suitable
hardware is available.

1. Confirm the hosted service is healthy before building:

   ```powershell
   curl.exe -fsS https://spiteroom-intake.shepta.dev/healthz
   curl.exe -fsS https://spiteroom-intake.shepta.dev/readyz
   ```

2. Build the packaged application with `RPE_INTAKE_ENDPOINT` absent. Release
   automation does not set this compile-time override, so the binary uses the
   production default `https://spiteroom-intake.shepta.dev`:

   ```powershell
   Remove-Item Env:RPE_INTAKE_ENDPOINT -ErrorAction SilentlyContinue
   cargo build -p rpe-gui -p rpe-agent --release
   $targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
   $sourceExe = Join-Path $targetDir "release\rpe-gui.exe"
   python scripts/check_git_sha.py $sourceExe
   $wix = "C:\Program Files\WiX Toolset v7.0\bin\wix.exe"
   New-Item -ItemType Directory -Force target\wix | Out-Null
   & $wix build -acceptEula wix7 -arch x64 `
     -d ProductVersion=0.2.0 `
     -d SourceExe=$sourceExe `
     -ext WixToolset.UI.wixext `
     -out "target\wix\Spiteroom-0.2.0-panic-qa-x64.msi" `
     "wix\Spiteroom.wxs"
   ```

3. Install the MSI. Trigger the controlled panic from PowerShell:

   ```powershell
   & "$env:ProgramFiles\Spiteroom\rpe-gui.exe" --test-panic
   ```

4. Launch Spiteroom normally. Confirm editing starts and the recovery
   notice appears without blocking the Library. Open Review and confirm it shows
   a 40-character build SHA, Windows, x86_64, the controlled panic message and
   location. Send, refresh the protected general operator inbox, and confirm
   exactly one `panic_report` appears with the reviewed values and no
   attachments. Record the submission ID, receipt ID, inbox item ID, app
   version, and build SHA without copying the local backtrace into the QA log.

## Loopback development QA

Loopback HTTP remains available only for a compile-time development build. It
must never be used for a distributed package; non-loopback HTTP endpoints are
rejected by the transport.

1. In the `spiteroom-intake` checkout, run `npm ci` once and then `npm run dev`.
   Keep the printed API and general inbox addresses open; their defaults are
   `http://127.0.0.1:8787` and `http://127.0.0.1:4173`.
2. Set `RPE_INTAKE_ENDPOINT` only while compiling the development binary, then
   remove it immediately:

   ```powershell
   $env:RPE_INTAKE_ENDPOINT = "http://127.0.0.1:8787"
   cargo build -p rpe-gui -p rpe-agent --release
   Remove-Item Env:RPE_INTAKE_ENDPOINT
   ```

3. Trigger and review the controlled panic as in the hosted procedure. Confirm
   one `panic_report` reaches the local inbox.
4. For offline recovery, trigger another controlled panic, stop Intake,
   relaunch, review and send, and close the app after it says the report is
   saved locally. Restart Intake and Spiteroom. Confirm the report arrives once
   and the recovery prompt does not return.
5. Trigger two more controlled panics. Use Dismiss for one and Delete for the
   other. Relaunch after each action and confirm neither report reaches Intake
   or prompts again.

Automated coverage exercises structured capture, size and count bounds,
malformed and legacy logs, exact queued-request recovery, receipt-gated
acknowledgement, loopback HTTP delivery, reviewed-send consent, privacy redaction,
dismiss, and delete.
