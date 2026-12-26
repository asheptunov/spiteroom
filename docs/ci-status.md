# Hosted CI status

**Single source of truth for whether GitHub Actions is expected to run.**
Read this *before* opening or updating a PR so you don't wait on checks that will
never start. Flip the one status line below when the state changes; the sections
under it explain how to work with each state and carry the standing CI
decisions, so read them too.

<!-- CI-STATUS: START -->
**Status: ENABLED** (since 2026-12-26)

The repository is public, so standard GitHub-hosted Actions runners are free and
unlimited. Hosted GitHub Actions runs `ci.yml` and `pr-gate.yml` automatically
on every pull request (and `ci.yml` on pushes to `main`), in addition to
`release.yml` on `v*` tags.

All hosted checks must be green before merging (`gh pr checks <N> --watch`).
**Do not run a full `scripts/ci-local.sh` locally before pushing** unless you
are debugging a Windows/macOS-specific issue or hosted CI is unavailable — run
the fast local pre-push check (`scripts/ci-local.sh gate arch lint --base
origin/main --pr-body-file .git/pr-body.md` plus targeted `cargo test -p
<crate>`), then push and let hosted CI run the full suite in parallel off your
machine.
<!-- CI-STATUS: END -->

## What this means for you (implementer or agent)

While status is **ENABLED**, hosted GitHub Actions is the merge gate:

```bash
cargo test -p <crate>                                                  # inner loop
scripts/ci-local.sh gate arch lint --base origin/main --pr-body-file .git/pr-body.md
```

Then push, open/update the PR, and watch hosted checks (`gh pr checks <N>
--watch`). Run `scripts/ci-local.sh parity` locally before pushing if you
changed render/color code. Full local `scripts/ci-local.sh` remains available
for offline work, Windows/macOS-specific verification, or if hosted CI goes
down.

While status is **TAG-ONLY** or **DISABLED**, the merge gate falls back to a
green **full** local CI run:

```bash
scripts/ci/bootstrap-tools.sh          # once per machine/lane
scripts/ci-local.sh --pr-body-file .git/pr-body.md
```

State it in the PR body when falling back to local CI:

```
local-ci: full run green; hosted Actions is tag-only (see docs/ci-status.md)
```

Follow the user's global merge guidance. If a local prerequisite genuinely
BLOCKs a local run (missing `gh` auth, python3, or a pinned tool), name the
exact blocked job and use the narrowest green result you *can* produce, per the
outage convention in `AGENTS.md`.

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
just to get that one check. That end state — hosted Actions running *only*
`release.yml` on `v*` tags — is the one in place now.

This blind spot is therefore permanent, not a gap awaiting a fix. `ci-local.sh`
validates *branches*; it has never validated post-merge `main`. It has already
cost twice — PR #217 landed a non-compiling `main`, and PR #192's merge dropped
CHANGELOG content. Validate the combined changes against the latest origin/main.
If main advances before delivery, integrate the new commits and rerun the
checks before pushing or merging.

The repo Actions toggle is all-or-nothing, which is why the tag-only state takes
two things and not one: Actions on repo-wide, *and* `ci.yml` / `pr-gate.yml`
narrowed to `workflow_dispatch` so they don't fire on push or PR. The narrowing
landed in #431; the settings flip is the owner's, done manually right after that
merged — only they can do it, and nothing in the repo can verify it. If tag
pushes produce no run at all, that flip is the first thing to check: the state
is then effectively still DISABLED. Do not re-add a `pull_request` or
`push: main` trigger to either workflow without reversing that decision
deliberately (see below); they would start billing again the moment they land.

## If per-PR CI is ever restored

Restoring full per-PR CI is a deliberate reversal of the tag-only decision
above, not a default to drift back into. It means re-adding the `pull_request`
(and `push: main`) triggers to `ci.yml` and `pr-gate.yml`, restoring the
`github.event_name`/`github.base_ref` plumbing those jobs used to read instead
of the `base` dispatch input, and confirming the billing headroom that caused
the original shutdown is actually there. Then replace the status block with:

```
**Status: ENABLED**

Hosted GitHub Actions runs on every push and PR. After opening a PR, watch it to
green (`gh pr checks <N> --watch`). Local `scripts/ci-local.sh` remains the
recommended pre-push gate — it catches fmt/clippy/gate failures without an
Actions round-trip — but it is no longer the *only* gate.
```

And if Actions gets switched off again at the repo level, restore:

```
**Status: DISABLED**

Hosted GitHub Actions is intentionally off: the repo is private and CI burned
through the monthly free minutes, so the owner disabled/limited it. Pushes and
PRs get **zero** workflow runs — this is silent, not a red check. Do **not**
open a PR and watch `gh pr checks`/`gh run watch` expecting them to go green;
they won't, and polling them is wasted effort.
```

Flipping between these three states is almost always an edit to the block above
and nothing else — the `/handoff` skill defers to this file for the live on/off
bit. `AGENTS.md`'s **Opening PRs** list is the one exception: it names the
current state inline, so correct it there too.
