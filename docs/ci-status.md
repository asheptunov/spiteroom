# Hosted CI status

**Single source of truth for whether GitHub Actions is expected to run.**
Read this *before* opening or updating a PR so you don't wait on checks that will
never start. Flip the one status line below when the state changes; the sections
under it explain how to work with each state and carry the standing CI
decisions, so read them too.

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

## The other cause of zero checks: a CONFLICTING PR

Zero workflow runs does **not** always mean the status above. When a PR's merge
state is CONFLICTING (the base moved and the branch conflicts), GitHub never
builds a test-merge commit, so no `pull_request` workflow runs at all — the PR
shows zero checks rather than red ones, which looks identical to an outage.

Closing and reopening the PR does not help, and neither does an empty commit.
Only making the PR mergeable again does: rebase onto the new base and
force-push. Hit on PR #94, after `main` moved under a stacked lane.

Check with `gh pr view <N> --json mergeStateStatus` before concluding anything
about hosted CI's state — but note GitHub computes that field lazily and often
returns `UNKNOWN` on the first call, which is **not** a clean bill of health.
Only an explicit non-`CONFLICTING` value rules this out; on `UNKNOWN`, re-query
after a few seconds or check `mergeable` alongside it.

## No post-merge check on `main` — by decision

Nothing validates `main` after a merge, and nothing is going to. A self-hosted
runner for a slim `main-integrity` job (lint + test on `push: main`) was
installed and working, then **torn down on 2026-07-25**: the owner does not want
this machine as a 24/7 CI runner, and does not want Actions re-enabled repo-wide
just to get that one check. The target end state is hosted Actions running
*only* `release.yml` on `v*` tags.

This blind spot is therefore permanent, not a gap awaiting a fix. `ci-local.sh`
validates *branches*; it has never validated post-merge `main`. It has already
cost twice — PR #217 landed a non-compiling `main`, and PR #192's merge dropped
CHANGELOG content. **The only defence is the human serializing QA and merge**,
so do not assume a green local run on your branch says anything about the state
of `main` after you land.

Note the repo Actions toggle is all-or-nothing: reaching the tag-only end state
means flipping Actions back on repo-wide *and* narrowing or removing the
`ci.yml` (`pull_request` + `push: main`) and `pr-gate.yml` (`pull_request`)
triggers, or they immediately start burning minutes again.

## When hosted CI comes back

Whoever re-enables Actions (raises the billing limit, or makes the repo public)
flips the block above. Which replacement to use depends on *why* it was
re-enabled — per the decision above, the intended end state is tag-only, so
full per-PR CI is a deliberate reversal, not the default.

If Actions was re-enabled for per-PR CI (a reversal of the tag-only plan):

```
**Status: ENABLED**

Hosted GitHub Actions runs on every push and PR. After opening a PR, watch it to
green (`gh pr checks <N> --watch`). Local `scripts/ci-local.sh` remains the
recommended pre-push gate — it catches fmt/clippy/gate failures without an
Actions round-trip — but it is no longer the *only* gate.
```

If Actions was re-enabled only to reach the tag-only end state (`ci.yml` and
`pr-gate.yml` triggers narrowed or removed):

```
**Status: TAG-ONLY**

Hosted GitHub Actions runs `release.yml` on `v*` tags only. Pushes and PRs still
get **zero** workflow runs by design — do not watch `gh pr checks` for them. The
per-PR merge gate remains a green full `scripts/ci-local.sh` run, exactly as
under DISABLED.
```

No other doc needs editing: `AGENTS.md` and the `/handoff` skill both defer to
this file for the live on/off bit.
