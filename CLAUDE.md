# Project guidance

## Opening PRs

CI has two independent jobs; both must be green before merging.

### PR gate (description quality)

The gate script (`scripts/pr_gate.py`) rejects the PR unless:

1. **`## How to verify`** (or `## How to reproduce`) section exists and is
   non-empty — put concrete CLI commands or GUI click-through steps here,
   not vague prose.
2. **Tests or justification, per crate** — for each crate with changed
   `crates/<name>/src/*.rs` files, the PR must *either* add/modify tests in
   that same crate (test files, or added `#[test]` lines in its diff) *or*
   include a justification line anywhere in the body:
   ```
   no-e2e: <reason, e.g. 'pure refactor, covered by existing smoke tests'>
   ```
3. **Ignored suites stay wired** — every `#[ignore]`-gated suite under
   `crates/*/tests/` must be invoked by name in some `.github/workflows/*.yml`.
   A new harness lands with its CI wiring in the same PR.
4. **Changelog for user-facing PRs** — a `feat`/`fix`/`perf` title touching
   `crates/` must update `CHANGELOG.md` (succinct bullet under `Unreleased`)
   or include `no-changelog: <reason>` in the body.

The gate re-runs on every push, so fixing the description after the fact works —
just `gh pr edit <N> --body "..."`.

### CI (build + tests)

- `cargo fmt --check` and `cargo clippy --workspace` (warnings = errors).
- All `cargo test --workspace` tests pass.
- Engine crates (`rpe-core`, `rpe-catalog`) need **≥ 80 % line coverage** on
  the diff (`cargo-llvm-cov` + `diff-cover`). Binary crates (`rpe-cli`,
  `rpe-gui`) are excluded from line coverage; they rely on smoke tests and the
  manual repro in `## How to verify`.

### Minimal PR body template

```markdown
## Summary
<what changed and why>

no-e2e: <reason>          ← include when no tests were added/changed

## How to verify
<concrete steps — CLI commands or GUI click-through>
```

---

## Parallel work lanes (git worktrees)

Multiple Claude sessions can work different issues concurrently without contending,
each in its own git worktree. The worktrees share one `.git` object store but have
independent working trees, indexes, and branches.

### Invariants

- **One lane = one worktree = one branch = one issue.** Keep a session's context to its
  own lane; do not peek at or build another lane's worktree.
- **Each lane gets its own `target-dir`** via a per-worktree `.cargo/config.toml`. This is
  the only real contention point: a *shared* target-dir makes concurrent `cargo build`/`test`
  block on cargo's build lock, silently serializing the lanes. Per-lane dirs avoid that.
- **Use a config *file*, not `CARGO_TARGET_DIR`.** Claude's shell does not persist env vars
  between tool calls, so an exported var would be dropped on the next build. `.cargo/config.toml`
  is read by cargo on every invocation. It is gitignored (`/.cargo/`), so it never dirties the
  tree or leaks into the PR.

### Create a lane

Use the `EnterWorktree` tool — it creates the worktree under `.claude/worktrees/<name>` on
branch `worktree-<name>`. After entering, **immediately** write a worktree-local cargo config
to avoid sharing the main target-dir:

```powershell
$lane = "issue-NN"   # short slug, e.g. issue-39-slider-calibration
New-Item -ItemType Directory -Force .cargo
Set-Content .cargo\config.toml "[build]`ntarget-dir = `"C:/Users/andri/.cache/rpe-target-$lane`""
```

Then rename the branch from `worktree-<name>` to the repo's `feat/issue-NN-…` convention:

```powershell
git branch -m worktree-$lane feat/$lane
```

### Tear down a lane (after the PR merges)

Use `ExitWorktree` to leave the worktree, then from the main checkout:

```powershell
$lane = "issue-NN"
git worktree remove .claude\worktrees\$lane
git branch -d feat/$lane
Remove-Item -Recurse -Force "C:\Users\andri\.cache\rpe-target-$lane"   # optional, reclaim disk
```

### Notes

- The human serializes QA + merge. After lane A merges, rebase the other open lanes on the
  updated `main` (`git rebase main` from within the lane) before continuing.
- If a lane runs the GUI, two instances can both open windows, but watch for fixed
  config/cache paths that both instances would read/write; parameterize per lane if it matters.
