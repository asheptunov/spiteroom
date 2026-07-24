# Hosted CI status

**Single source of truth for whether GitHub Actions is expected to run.**
Read this *before* opening or updating a PR so you don't wait on checks that will
never start. Flip the one status line below when the state changes — nothing else
in this file is load-bearing.

<!-- CI-STATUS: START -->
**Status: DISABLED** (since 2026-07-13)

Hosted GitHub Actions is intentionally off: the repo is private and CI burned
through the monthly free minutes, so the owner disabled/limited it. Pushes and
PRs get **zero** workflow runs — this is silent, not a red check. Do **not**
open a PR and watch `gh pr checks`/`gh run watch` expecting them to go green;
they won't, and polling them is wasted effort.
<!-- CI-STATUS: END -->

## What this means for you (implementer or agent)

While status is **DISABLED**, the merge gate is a green **full** local CI run:

```bash
scripts/ci/bootstrap-tools.sh          # once per machine/lane
scripts/ci-local.sh --pr-body-file .git/pr-body.md
```

`scripts/ci-local.sh` mirrors every `.github/workflows/{ci,pr-gate}.yml` job, so
a green full run is the stand-in for green hosted CI. State it in the PR body:

```
local-ci: full run green; hosted Actions disabled (see docs/ci-status.md)
```

Then hand back / merge on the human's QA — do **not** loop on `gh pr checks`.
If a local prerequisite genuinely BLOCKs the full run (missing `gh` auth,
python3, or a pinned tool), name the exact blocked job and use the narrowest
green result you *can* produce, per the outage convention in `AGENTS.md`.

## When hosted CI comes back

Whoever re-enables Actions (raises the billing limit, or makes the repo public)
flips the block above to:

```
**Status: ENABLED**

Hosted GitHub Actions runs on every push and PR. After opening a PR, watch it to
green (`gh pr checks <N> --watch`). Local `scripts/ci-local.sh` remains the
recommended pre-push gate — it catches fmt/clippy/gate failures without an
Actions round-trip — but it is no longer the *only* gate.
```

No other doc needs editing: `AGENTS.md` and the `/handoff` skill both defer to
this file for the live on/off bit.
