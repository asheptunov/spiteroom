<!--
The CI "PR gate" checks the sections below. A PR cannot merge unless:
  - "How to verify / reproduce" is filled in, and
  - tests were added/changed, OR you add a line:  no-e2e: <reason>
-->

## What & why

<!-- What does this change do, and why? Link the issue: Closes #NNN -->

Closes #

## How to verify / reproduce

<!-- REQUIRED. Concrete steps so a reviewer can exercise this without reading code.
     - Engine/CLI: exact commands, e.g.
         cargo run -p rpe-cli -- --catalog /tmp/t.rpedb import ./samples
         cargo run -p rpe-cli -- --catalog /tmp/t.rpedb develop set 1 --exposure 0.5
     - GUI: steps to click through, what you should see. -->

## Tests

- [ ] Unit tests added/updated
- [ ] E2E / regression test added/updated (engine or CLI)
<!-- If you intentionally added no tests, justify here (uncomment and edit):
no-e2e: -->

## Changelog

- [ ] `CHANGELOG.md` updated for user-facing changes, or not needed because:

## Notes

<!-- Screenshots, perf numbers, follow-ups, anything else. -->
