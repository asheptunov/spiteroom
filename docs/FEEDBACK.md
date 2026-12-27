# Send Feedback

Both interfaces offer **Send Feedback…** in the File menu and under
**Settings > Support**. An optional shortcut can be assigned to
`app.send-feedback`; it has none by default. The window works on Windows, macOS
and Linux.

## What is sent

| Kind in the window | Intake kind       | Title     | Description   |
| ------------------ | ----------------- | --------- | ------------- |
| Problem            | `bug_report`      | `title`   | `description` |
| Suggestion         | `feature_request` | `title`   | `description` |

With it go the app version, the full build SHA, the platform, the architecture,
the consent time, the time of sending and a random submission ID. Choosing
**Send** is the consent, recorded as disclosure `feedback-2`.

The title holds 256 bytes and the description about 16,000 bytes. The fields
stop at the last whole character that fits. The largest possible request is
under the hosted limit of 256 KiB. The service deletes report content after 30
days; its backups expire later.

### Email address

**Allow contacting me about this** is off for every new report. Turning it on
shows an email field that must be filled in. The intake contract has no contact
field, so the address is sent as the last line of the description:
`Contact allowed: name@example.com`. Take that line out before copying a report
into a public issue. The hosted inbox cannot create issues itself.

### App log

A problem can carry the newest part of `<data>/logs/app.log`, up to 16,384
bytes, in the contract's `actual` field. It is on by default, can be turned off,
and never goes with a suggestion. The person can read the exact text first. When
a log is sent, `diagnostic_attachment` is `true` in the consent, although the
text is not an attachment.

The first line adds the interface, window size and display scale. The log itself
records the app version, build and graphics hardware at each start.

`rpe_diagnostics::log_excerpt` removes paths, photo names, email addresses, the
user name and anything in double quotes, because the log quotes the names people
give to folders and Develop versions. Other text stays, so put any name that a
person chose in quotes when you log it.

## Delivery

Choosing Send first saves the report in `<data>/intake/feedback`, then a
background worker delivers it. `<data>` is `%LOCALAPPDATA%\Spiteroom` on Windows
and `~/Library/Application Support/Spiteroom` on macOS.

The directory is separate from the crash report spool, `<data>/intake/spool`,
because the crash worker drains its whole spool and ignores entries it does not
know.

- Accepted: the window shows the receipt ID.
- No connection, a timeout or a server fault: the report is retried with backoff
  while the app is open, and again at each start, for up to 30 days.
- Refused: the window shows the reason and puts the text back in the form. After
  a restart it waits until the form is empty.

A draft that has not been sent lasts until the app closes.

A build without a 40-character commit hash cannot send, and the window says why.

## Trying it against a local server

Never test against the hosted service. The address is fixed when the app is
compiled. In the `spiteroom-intake` checkout run `npm run dev`, then:

```powershell
$env:RPE_INTAKE_ENDPOINT = "http://127.0.0.1:8787"
cargo build -p rpe-gui
Remove-Item Env:RPE_INTAKE_ENDPOINT
$target = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$env:LOCALAPPDATA = "$env:TEMP\spiteroom-feedback-test"
& "$target\debug\rpe-gui.exe"
Remove-Item -Recurse -Force "$env:TEMP\spiteroom-feedback-test"
```

The temporary `LOCALAPPDATA` keeps a queued test report away from an installed
copy, which would send it to the hosted service. Close that PowerShell window
afterwards, since the variable lasts until then. On macOS, set `HOME` to a
temporary folder for the launched app instead.

Automated tests use their own server on 127.0.0.1. A test build of the GUI
refuses to start the feedback worker for any other address. Rebuild without
`RPE_INTAKE_ENDPOINT` before packaging.
