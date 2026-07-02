# Project guidance

## Opening PRs

CI has two independent jobs; both must be green before merging.

### PR gate (description quality)

The gate script (`scripts/pr_gate.py`) rejects the PR unless:

1. **`## How to verify`** (or `## How to reproduce`) section exists and is
   non-empty — put concrete CLI commands or GUI click-through steps here,
   not vague prose.
2. **Tests or justification** — if any `crates/*/src/*.rs` file changed, the PR
   must *either* add/modify test files (or add `#[test]` lines in the diff)
   *or* include a justification line anywhere in the body:
   ```
   no-e2e: <reason, e.g. 'pure refactor, covered by existing smoke tests'>
   ```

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
- **Lane worktrees live on the native Linux fs** under `/home/andriy/rpe-lanes/<lane>`,
  never on `/mnt/c` (9p is slow for build I/O, and lanes don't need Windows visibility).
  The primary `/mnt/c/.../RawPhotoEditor` checkout stays put — it's the human's QA/merge
  checkout.
- **Each lane gets its own `target-dir`** via a per-worktree `.cargo/config.toml`. This is
  the only real contention point: a *shared* target-dir makes concurrent `cargo build`/`test`
  block on cargo's build lock, silently serializing the lanes. Per-lane dirs avoid that.
- **Use a config *file*, not `CARGO_TARGET_DIR`.** Claude's shell does not persist env vars
  between tool calls, so an exported var would be dropped on the next build. `.cargo/config.toml`
  is read by cargo on every invocation. It is gitignored (`/.cargo/`), so it never dirties the
  tree or leaks into the PR.

### Create a lane (run from the main checkout)

```bash
LANE=issue-NN                                    # short slug, e.g. issue-31 or wb-tint
WT=/home/andriy/rpe-lanes/$LANE
git worktree add -b lane/$LANE "$WT" main
mkdir -p "$WT/.cargo"
cat > "$WT/.cargo/config.toml" <<EOF
[build]
target-dir = "/home/andriy/.cache/rpe-target-$LANE"
EOF
# Then launch a new Claude session with cwd = $WT
```

### Tear down a lane (after the PR merges)

```bash
LANE=issue-NN
git worktree remove /home/andriy/rpe-lanes/$LANE
git branch -d lane/$LANE
rm -rf /home/andriy/.cache/rpe-target-$LANE      # reclaim disk (optional)
```

### Notes

- The human serializes QA + merge. After lane A merges, rebase the other open lanes on the
  updated `main` (`git -C <wt> rebase main`) before continuing — ordinary small-conflict territory.
- If a lane runs the GUI, two instances can both open windows under WSLg, but watch for fixed
  config/cache paths that both instances would read/write; parameterize per lane if it matters.
