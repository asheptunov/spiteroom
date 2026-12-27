# Parallel work lanes (git worktrees)

Operational reference for running several agent sessions against this repo at
once. `AGENTS.md` carries the short version and the invariants an agent must
follow; this file carries the commands, the tuning knobs, and the reasoning.

Multiple agent sessions can work different issues concurrently without
contending, each in its own git worktree. The worktrees share one `.git` object
store but have independent working trees, indexes, and branches.

## Invariants

- **One lane = one worktree = one branch = one issue.** Keep a session's context
  to its own lane; do not peek at or build another lane's worktree. The one
  exception is automatic: `scripts/fetch-sample.sh` copies test fixtures from
  another worktree's `samples/` and checks each copy against the manifest.
- **Each lane gets its own `target-dir`** via a per-worktree
  `.cargo/config.toml`. This is the only real contention point: a *shared*
  target-dir makes concurrent `cargo build`/`test` block on cargo's build lock,
  silently serializing the lanes. Per-lane dirs avoid that.
- **Use a config *file*, not the `CARGO_TARGET_DIR` env var.** An agent's shell
  may not persist env vars between commands, so an exported var can be dropped on
  the next build. `.cargo/config.toml` is read by cargo on every invocation. It
  is gitignored (`/.cargo/`), so it never dirties the tree or leaks into the PR.
- **The template also caps `jobs = 6`.** This is a *floor* for bare `cargo`
  invocations in the lane, which no cross-lane coordination can reach. Runs
  through `scripts/ci-local.sh` instead get a slice from the global CPU
  semaphore (below), which overrides this via `CARGO_BUILD_JOBS`.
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
a worktree-local cargo config pointing `target-dir` at `~/.cache/rpe-target-<lane>`
(matching the `rpe-target-*` prefix so `scripts/reap-lanes.sh` automatically
reclaims the cache when the lane finishes):

```powershell
# Windows (PowerShell)
$lane = "issue-NN"   # short slug, e.g. issue-39-slider-calibration
$target = "$($HOME -replace '\\','/')/.cache/rpe-target-$lane"
git worktree add ".claude/worktrees/$lane" -b "feat/$lane"
New-Item -ItemType Directory -Force ".claude/worktrees/$lane/.cargo"
Set-Content ".claude/worktrees/$lane/.cargo/config.toml" `
  "[build]`nrustc-wrapper = `"sccache`"`ntarget-dir = `"$target`"`njobs = 6"
```

```bash
# macOS / Linux
lane="issue-NN"
git worktree add ".claude/worktrees/$lane" -b "feat/$lane"
mkdir -p ".claude/worktrees/$lane/.cargo"
cat > ".claude/worktrees/$lane/.cargo/config.toml" <<EOF
[build]
rustc-wrapper = "sccache"
target-dir = "$HOME/.cache/rpe-target-$lane"
jobs = 6
EOF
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
`jobs` (cargo resolves env before config), which is how the CPU semaphore below
takes precedence over a lane's static `jobs`.

## Global CPU budget (the semaphore)

A per-lane `jobs` cap cannot keep the machine usable, for two reasons:

- **It only caps compilation**, and only the process count at that — see the
  three knobs below.
- **It is per-run.** N concurrent lanes take N x the cap, while a lone run on an
  idle machine is throttled for no reason.

So `scripts/ci-local.sh` claims a slice from a semaphore shared by every run on
the machine (`rpe_cpu_claim` in `scripts/ci/lib.sh`). The budget is derived from
the host — `nproc` minus a reserve kept free for interactive work — so the same
code is sensible on a laptop and a workstation. Claims live in
`~/.cache/rpe-cpu-sem/`, outside the repo, so they span worktrees *and* separate
clones.

### Three independent parallelism knobs

The slice is exported to all three. Each bounds a different dimension, and
capping only some leaves the machine saturated — which is exactly how this was
found:

| Export | Bounds | If left unset |
| --- | --- | --- |
| `CARGO_BUILD_JOBS` | concurrent `rustc` **processes** | all cores |
| `RUST_TEST_THREADS` | concurrent **tests** in a harness | `available_parallelism()` — all cores |
| `RAYON_NUM_THREADS` | threads **inside** a single test | `available_parallelism()` — all cores |

`rpe-core` uses rayon (`par_chunks_*` in `render.rs`, plus `denoise` and
`geometry`) with no explicit pool configuration, so one test calling the render
path sizes a pool across every core no matter what the other two say. Measured
during a gate run correctly pinned to a slice of 2, the `decode_formats` harness
alone drew **1781 % CPU — about 17.8 of 20 cores — from a single process**.
Capping `RAYON_NUM_THREADS` takes that harness from 25 threads to 7, and the
`pipeline` bench from 24 to 6 (both reproducible across trials).

`RUST_TEST_THREADS` is *not* redundant with `RAYON_NUM_THREADS`: the first
bounds how many tests run at once, the second how wide each one goes.

**The `bench` job is deliberately exempt from the rayon cap.** It measures render
throughput, so running it at 2 threads would record every timing as a 2-thread
number — internally consistent, but not comparable to any past or hosted
baseline. `scripts/ci/jobs/bench.sh` unsets `RAYON_NUM_THREADS` for that reason;
it is the one job where saturating the machine is the point, and it is brief.
Compilation and harness scheduling stay capped there, since neither affects a
measured timing.

| Env var | Default | Meaning |
| --- | --- | --- |
| `RPE_CPU_USER_RESERVE` | `4` | CPUs never claimable by builds, in total |
| `RPE_CPU_MAX_SLICE` | `4` | Ceiling for *one* run — **raise for faster solo runs on a machine you aren't using** |
| `RPE_CPU_MIN_SLICE` | `2` | Floor per run, so a late arrival is never starved |
| `RPE_CPU_SEM` | `1` | `0` disables the semaphore entirely |
| `RPE_CPU_SEM_DIR` | `~/.cache/rpe-cpu-sem` | Where claims live |
| `RPE_CPU_LOCK_WAIT` | `10` | Seconds to wait for another run's lock before taking it over |
| `RPE_CPU_CLAIM_TTL` | `14400` | Seconds before a claim with a recycled PID is reaped |

Runs that overlap split the ceiling between them, down to the floor, so the
total load stays close to that of one lone run. Dividing only the budget would
let two runs take the full ceiling each. A run of `gate` alone, which is what the
pre-push hook starts, compiles nothing and takes no claim. An explicit `CARGO_BUILD_JOBS` in your
own shell is respected and disables the claim.

**The reserve alone is not enough, which is why there are two knobs.** The
reserve bounds the *total*, so without a per-run ceiling a lone run correctly
claims the entire budget, and on this machine that pegged every logical
processor. On macOS and Linux the run also lowers its own priority. On Windows it
stays at normal priority, so the job limits are what keep the desktop responsive.

**Why not low priority on Windows.** On a CPU with fast and efficiency cores,
Windows queues `BelowNormal` programs on the efficiency cores, even when other
builds fill those and fast cores are idle. Measured on the machine below beside
other lanes' builds (2026-12-27): `where.exe` started in 0.3 to 0.7 seconds at
normal priority and had not finished after 8 seconds at `BelowNormal`. Every step
of a build starts programs, so whole runs stalled. Turning off Windows power
saving for the program did not help.

**The slice counts processes, not threads — which is why the default is well below the core count.**
Measured on this workspace, each `rustc` carries about **7 threads** of its own,
and cargo runs `slice` of them concurrently, plus linkers. Actual load is
therefore at least `7 x slice`:

| `RPE_CPU_MAX_SLICE` | rustc procs | approx. threads | Effect on 20 CPUs |
| --- | --- | --- | --- |
| 16 | 16 | ~112 | every core pegged; the machine freezes |
| 8 | 8 | ~56 | high utilization, still heavy |

The default is 4, chosen from cold runs of `gate arch lint parity` with no other
build running (i9-12900H, 20 threads, 2026-12-27, nobody using the computer):

| `RPE_CPU_MAX_SLICE` | Cold run | Average CPU | Peak `rustc` threads |
| --- | --- | --- | --- |
| 2 | 20m 20s | 16 % | 20 |
| **4** (default) | 10m 30s | 25 % | 40 |
| 6 | 8m 37s | 30 % | 60 |

A warm run took 2 to 3 minutes at every setting, nearly all of it running the
parity tests. Two overlapping runs still get 2 each.

Capping `-Ccodegen-units` was tried as a way to shrink rustc's own thread pool
and measured to make no difference (default/8/2 gave 7/10/10 peak threads), so
the process count is the only effective lever. Verified by pinning a live run to
two cores: total CPU fell to under 10 % with 18 of 20 cores idle.

**Known limitation — claim-time sizing, not live rebalancing.** A run sizes its
slice when it claims, and `ci-local.sh` re-claims at each job boundary. A run
that starts alone correctly takes the whole budget and only gives cores back at
its next boundary, so the total can transiently exceed the budget when several
runs start at once. Fixing that exactly needs a jobserver, which would still not
cover libtest's threads; see issue #441.

**Builds can be much slower while nobody uses the computer.** On a CPU with fast
and efficiency cores, Windows can keep windowless programs on the efficiency
cores. After five hours without input, test programs at both normal and
`BelowNormal` priority ran only on the 8 efficiency threads of the machine above,
with the 12 fast ones about 95 % idle. Builds that overlap then compete for those
8 threads. A program can opt out for itself, but the programs it starts do not
inherit that, so the scripts cannot turn it off once for a whole run.

### Keep one toolchain and one RUSTFLAGS per lane

Cargo reuses nothing across Rust toolchains, and on Windows the pinned version
can be installed as both `x86_64-pc-windows-gnu` and `x86_64-pc-windows-gnullvm`.
A run that picks the other one rebuilds the whole lane. `ci-local.sh` compares
its toolchain with the one recorded in the lane's `target/.rustc_info.json`, and
prints a `[toolchain]` warning with the `RUSTUP_TOOLCHAIN` value to use when they
differ.

A different `RUSTFLAGS` has the same effect, dependencies included. That is why
`ci-local.sh` leaves it alone and denies warnings through clippy's arguments
(`cargo clippy ... -- -D warnings`), so its builds are shared with your own
`cargo` commands. Hosted CI sets `RUSTFLAGS="-D warnings"` for every job.

### Empty terminal windows on Windows

Agent tools start Git Bash without a console. Each program it runs then gets a
hidden console from a helper that must answer within 10 seconds. On an overloaded
machine it can miss that, and Git Bash opens a visible, empty window instead.
`ci-local.sh` and the pre-push hook restart themselves once with `exec`, which
gives the whole run a single hidden console. Other commands started by an agent
can still open a window, so the lasting remedy is not to overload the machine.

## Tear down a lane (after the PR merges)

From the main checkout:

```powershell
$lane = "issue-NN"
git worktree remove ".claude/worktrees/$lane"
git branch -d "feat/$lane"
Remove-Item -Recurse -Force "$HOME/.cache/rpe-target-$lane"   # optional, reclaim disk
```

### Automatic hourly lane reaper (opt-in)

Install the hourly `:47` scheduler once per machine:

* **Windows:** `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/reap-lanes-windows.ps1 install`
* **macOS:** `bash scripts/reap-lanes-macos.sh install`
* **Linux / WSL:** `bash scripts/reap-lanes-linux.sh install`

For superseded/squashed lanes whose GitHub issue is already closed, run an
explicit pass: `bash scripts/reap-lanes.sh --issue-proof` (archives any
uncommitted diff under `~/scratch/rpe-lane-archive/` before removing).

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
