# Project guidance

## PR gate (read before opening or revising a PR)

Every PR is checked by `scripts/pr_gate.py` (CI job "PR description + tests-or-justify").
It **rejects the PR** unless the body has a non-empty `## How to verify / reproduce`
section with concrete steps, and — if `crates/*/src` changed — tests changed too or the
body carries a `no-e2e: <reason>` line. Full rules: `CONTRIBUTING.md`.

Because `gh pr create --body …` bypasses `.github/PULL_REQUEST_TEMPLATE.md`, **any body
you write by hand must include the `## How to verify / reproduce` header** — the words
"How it works" or "Tested with …" do NOT satisfy the gate.

The same check runs locally so you never eat a CI round-trip:

- A **`pre-push` hook** (`scripts/hooks/pre-push`, installed via `core.hooksPath`) hard-blocks
  a push when the branch's live PR body fails the gate.
- Before `gh pr create`, validate a draft body: `python3 scripts/pr_gate.py --body-file <file>`.

If you cloned/created a checkout without the hook, install it once:
`git config core.hooksPath scripts/hooks`.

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
git -C "$WT" config core.hooksPath scripts/hooks   # install the local PR gate hook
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
