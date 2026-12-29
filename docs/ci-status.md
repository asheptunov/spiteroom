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
the fast local pre-push check (`scripts/ci-local.sh gate arch fmt --base
origin/main --pr-body-file .git/pr-body.md` plus targeted `cargo test -p
<crate>`), then push and let hosted CI run the full suite in parallel off your
machine.
<!-- CI-STATUS: END -->

## What this means for you (implementer or agent)

While status is **ENABLED**, hosted GitHub Actions is the merge gate:

```bash
cargo test -p <crate>                                                  # inner loop
scripts/ci-local.sh gate arch fmt --base origin/main --pr-body-file .git/pr-body.md
```

Then push, open/update the PR, and watch hosted checks (`gh pr checks <N>
--watch`). Run `scripts/ci-local.sh parity` locally before pushing if you
changed render/color code, and `scripts/ci-local.sh lint` if you changed code
that only compiles on Windows or macOS, which hosted lint never sees. Full local
`scripts/ci-local.sh` remains available for offline work, Windows/macOS-specific
verification, or if hosted CI goes down.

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

## What runs on `main`, and what doesn't

`ci.yml` runs on every push to `main` as well as on pull requests, so a merge
that breaks the combined code shows up there. It reports after the fact and
doesn't undo anything: two branches that pass on their own can still break
`main` together. That has happened twice (PR #217 landed code that didn't
compile, and PR #192's merge dropped CHANGELOG content). If `main` advances
before you merge, integrate the new commits and rerun the checks first.

Hosted CI runs its jobs on Linux. `clippy` on macOS runs only when the workflow is
started by hand, before a release. It doesn't run tests on macOS or Windows.

## If hosted CI goes away again

Pull request checks were off until 26 December 2026, first because the
repository was private and used up its free Actions minutes, and then by choice
until it was public. Standard runners cost nothing for a public repository, so
that reason is gone. It would come back if the repository were made private.

If that happens, change the status block at the top to one of these, and correct
the state that `AGENTS.md` names under **Opening PRs**.

Only `release.yml` runs, on `v*` tags. This needs `ci.yml` and `pr-gate.yml`
narrowed to `workflow_dispatch`:

```
**Status: TAG-ONLY**

Hosted GitHub Actions runs only `release.yml`, on `v*` tags. Pushes and PRs get
**zero** workflow runs. Use a full local CI run as the merge gate.
```

Actions is switched off for the whole repository, which only the owner can do:

```
**Status: DISABLED**

Hosted GitHub Actions is off. Pushes and PRs get **zero** workflow runs. This is
silent, not a red check, so do **not** wait for `gh pr checks` or `gh run watch`.
Use a full local CI run as the merge gate.
```
