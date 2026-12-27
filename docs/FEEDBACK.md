# Send Feedback

Both interfaces offer **Send Feedback…** in the File menu and in Settings. An
optional shortcut can be assigned to `app.send-feedback`; it has none by
default. The window works on Windows, macOS and Linux.

## What is sent

There is no kind for questions, because nobody can reply to a report.

| Kind in the window | Intake kind       | Title     | Description   |
| ------------------ | ----------------- | --------- | ------------- |
| Problem            | `bug_report`      | `title`   | `description` |
| Idea               | `feature_request` | `title`   | `description` |

With it go the app version, the full build SHA, the platform, the architecture,
the consent time, the time of sending and a random submission ID. There are no
attachments and no contact field. Choosing **Send** is the consent, recorded as
disclosure `feedback-1` with `diagnostic_attachment: false`.

The title holds 256 bytes and the description 16,384 bytes. The fields stop at
the last whole character that fits. The largest possible request is under the
hosted limit of 256 KiB. The service deletes report content after 30 days;
its backups expire later.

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
