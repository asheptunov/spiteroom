# Parallel work lanes (git worktrees)

Operational reference for running several agent sessions against this repo at
once. `AGENTS.md` carries the short version and the invariants an agent must
follow; this file carries the commands, the tuning knobs, and the reasoning.

Multiple agent sessions can work different issues concurrently without
contending, each in its own git worktree. The worktrees share one `.git` object
store but have independent working trees, indexes, and branches.

## Invariants

- **One lane = one worktree = one branch = one issue.** Keep a session's context
  to its own lane; do not peek at or build another lane's worktree.
- **Each lane gets its own `target-dir`** via a per-worktree
  `.cargo/config.toml`. This is the only real contention point: a *shared*
  target-dir makes concurrent `cargo build`/`test` block on cargo's build lock,
  silently serializing the lanes. Per-lane dirs avoid that.
- **Use a config *file*, not the `CARGO_TARGET_DIR` env var.** An agent's shell
  may not persist env vars between commands, so an exported var can be dropped on
  the next build. `.cargo/config.toml` is read by cargo on every invocation. It
  is gitignored (`/.cargo/`), so it never dirties the tree or leaks into the PR.
- **The template also caps `jobs = 6`.** Two lanes building concurrently at the
  default (all logical CPUs each) contend hard on a single machine; 6 keeps two
  concurrent lanes at <=12 of this machine's 20 threads. This is separate from
  `scripts/ci-local.sh`'s own background-priority throttle (see its
  `RPE_CI_THROTTLE` env var) — the lane template's `jobs = 6` applies to any
  `cargo` invocation in the lane, not just CI runs.
- **The template repeats `rustc-wrapper = "sccache"`.** A lane's own
  `.cargo/config.toml` shadows the repo-root one *entirely* — cargo does not
  merge `[build]` tables across config files; the nearest file in the walk-up
  wins outright. So a lane that only sets `target-dir` silently drops the root's
  sccache wrapper and cold-builds every dependency from scratch. The template
  must restate the wrapper in each lane so lanes get cache hits too. (This
  matters only if you use sccache; see CONTRIBUTING.md's **Build cache**
  section. If sccache isn't installed, drop the line — a missing wrapper binary
  fails the build.)

## Create a lane

**Before creating the worktree, check free disk space.** A new lane's target-dir
is the exact pressure that exhausts a nearly-full disk, and catching that at
first build is too late — the lane (and its git worktree, its cargo config)
already exists. From the main checkout:

```bash
source scripts/ci/lib.sh
rpe_require_free_space "lane-create" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"
```

If it blocks, don't widen parallelism to work around it — queue the lane and
free space first (cap the compiler cache, clean an idle lane's rebuildable
target dir, or run `scripts/reap-lanes.sh` for genuinely finished work). This
check is optional tooling (see **Optionality model** below): it protects a
local convenience workflow, not a required gate, and is skippable with
`RPE_DISK_CHECK=0`.

Create the worktree under `.claude/worktrees/<name>`, then **immediately** write
a worktree-local cargo config so it doesn't share the main target-dir:

```powershell
$lane = "issue-NN"   # short slug, e.g. issue-39-slider-calibration
git worktree add ".claude/worktrees/$lane" -b "feat/$lane"
New-Item -ItemType Directory -Force ".claude/worktrees/$lane/.cargo"
Set-Content ".claude/worktrees/$lane/.cargo/config.toml" `
  "[build]`nrustc-wrapper = `"sccache`"`ntarget-dir = `"C:/Users/andri/.cache/rpe-target-$lane`"`njobs = 6"
```

Use the repo's `feat/issue-NN-…` / `fix/issue-NN-…` branch convention. (Claude
Code sessions can use the `EnterWorktree` tool, which creates the worktree on a
`worktree-<name>` branch; rename it with `git branch -m worktree-$lane
feat/$lane` afterward.)

Machine-specific tuning beyond the `jobs = 6` default — CPU affinity masks,
a different jobs count for a single-lane session — belongs in that lane's own
untracked `.cargo/config.toml` or shell env, never in a committed file. For
example, this machine's E-cores are logical CPUs 12-19 (mask `0xFF000`); pin a
build to them with PowerShell's `(Get-Process -Id <pid>).ProcessorAffinity =
0xFF000` if you want a lane to stay off the P-cores entirely.

Note: `CARGO_BUILD_JOBS` (an env var) always outranks `.cargo/config.toml`'s
`jobs` (cargo resolves env before config). `scripts/ci-local.sh` exports
`CARGO_BUILD_JOBS=6` for its own throttled runs unless it's already set in
your shell — so if you raise or lower a lane's `jobs` past 6 for `cargo`
invocations *outside* `ci-local.sh`, also set `CARGO_BUILD_JOBS` in the
lane's shell to match, or `ci-local.sh` runs in that lane will silently fall
back to 6.

## Tear down a lane (after the PR merges)

From the main checkout:

```powershell
$lane = "issue-NN"
git worktree remove ".claude/worktrees/$lane"
git branch -d "feat/$lane"
Remove-Item -Recurse -Force "C:/Users/andri/.cache/rpe-target-$lane"   # optional, reclaim disk
```

## Notes

- The human serializes QA + merge. After lane A merges, rebase the other open
  lanes on the updated `main` (`git rebase main` from within the lane) before
  continuing.
- If a lane runs the GUI, two instances can both open windows, but watch for
  fixed config/cache paths that both instances would read/write; parameterize
  per lane if it matters.

## Admission control

A transcript audit of implementer stalls found the overwhelming majority were
environmental — a full disk, not a design decision — and that starting several
lanes at once on a nearly-full disk can make them **fail simultaneously and
correlatedly**, costing hours per lane. `scripts/reap-lanes.sh` only reclaims
space from finished (merged/closed) lanes; it cannot free a single byte during
a live-lane disk-pressure incident, because it deliberately leaves dirty and
open lanes alone. Cleanup is a recovery lever for finished work, never a fix
for pressure from lanes that are still running.

The mechanism that actually helps is **a gate before work starts**, not a
better janitor:

- **Admission rule:** a new lane should not start unless
  `free space >= reserve + one lane budget` (see the measured, overridable
  thresholds `RPE_DISK_RESERVE_GB` / `RPE_DISK_LANE_BUDGET_GB` /
  `RPE_DISK_WORST_LANE_GB` next to `rpe_require_free_space()` in
  `scripts/ci/lib.sh`). When the arithmetic doesn't allow a lane, **queue it**
  — never widen parallelism because the DAG looks wide.
- **Leave the lane clean.** A dirty lane (uncommitted changes, unmerged
  branch) can never be reclaimed by the reaper and pins its target-dir's
  gigabytes indefinitely. Commit or discard before stepping away from a lane.

### Optionality model

Everything in this repo's tooling falls into exactly one of three tiers:

| Tier | What it is | Obligation |
| --- | --- | --- |
| Required | Correctness gates every contributor must pass | Must not depend on optional tooling |
| Recommended | Conventions that make lanes cheap and reclaimable | Documented, not enforced |
| Optional | Personal tooling (reaper, skills, tier agents) | Must be ignorable with zero loss |

The governing rule: **no required workflow may depend on optional tooling.**
`scripts/reap-lanes.sh` is Optional, not generic infrastructure — it pins a
specific origin, needs authenticated `gh`, and checks for this repo's
`AGENTS.md` — so nothing required may call it, and a contributor who never
touches it loses nothing. The disk-admission check above is similarly
Optional/Recommended: it can warn and block the *local* `ci-local.sh`
convenience script, but it is not and must not become a required gate that a
contributor without the override env vars can't satisfy or bypass.
