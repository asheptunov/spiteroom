# Contributing

Trunk-based workflow with a headless engine (`rpe-core`, `rpe-catalog`) decoupled from the UI (`rpe-gui`).

## Machine setup

Run once per machine from the repo root (safe to re-run):

```bash
scripts/setup.sh                       # install everything
scripts/setup.sh sccache hooks         # install a subset
scripts/setup.sh --skip reaper         # skip a component
scripts/setup.sh --list                # show available components
```

Components installed by `scripts/setup.sh`:

- **`sccache`** (`scripts/setup-sccache.sh`) — installs pinned `sccache` and writes the gitignored main-checkout `.cargo/config.toml` (shared 20 GB compile cache at `~/.cache/sccache`, `cargo gui`/`cargo rpe` aliases from `.cargo/aliases.toml`, and LLD linker on Windows). Every worktree under `.claude/worktrees/` inherits it automatically.
- **`hooks`** (`scripts/ci/check-hooks.sh --install`) — points `core.hooksPath` at `scripts/hooks` so the pre-push PR gate runs automatically (`git push --no-verify` bypasses in an emergency).
- **`tools`** (`scripts/ci/bootstrap-tools.sh`) — installs pinned local CI tools (`rustfmt`, `clippy`, `llvm-tools-preview`, `cargo-llvm-cov`, `cargo-deny`, `diff-cover`).
- **`reaper`** — installs the hourly `:47` cleanup job for merged worktrees, unclaimed `~/.cache/rpe-target-*` dirs, and merged local branches (`reap-lanes-macos.sh` / `reap-lanes-windows.ps1` / `reap-lanes-linux.sh`).

Platform notes:

- **Windows:** install an `ucrt-x86_64` [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) release and put its `bin` folder on `PATH` *before* running `setup.sh` so Cargo links with LLD instead of GNU ld (which drops Windows imports like `MapViewOfFile`). Keep all lanes on the same toolchain (`x86_64-pc-windows-gnu`).
- **macOS:** the LaunchAgent installer refuses checkouts under `Desktop`, `Documents`, or `Downloads` (background `launchd` jobs lack TCC access there). Move the checkout to e.g. `~/src/spiteroom` and re-run `scripts/setup.sh` to enable hourly reaping, or run `bash scripts/reap-lanes.sh` manually.
- **Manual / closed-issue reaping:** preview with `bash scripts/reap-lanes.sh --dry-run`; also reclaim lanes whose GitHub issue is closed with `bash scripts/reap-lanes.sh --issue-proof` (archives dirty diffs to `~/scratch/rpe-lane-archive/` first).

## Day-to-day commands

```bash
cargo gui                                         # debug rpe-gui (via .cargo/aliases.toml)
cargo gui-release                                 # optimized rpe-gui
cargo rpe --catalog /tmp/t.rpedb import ./samples # CLI
cargo test --workspace                            # workspace tests
cargo fmt --all                                   # format
scripts/fetch-sample.sh                           # fetch RAW fixtures (needs authenticated gh)
scripts/ci-local.sh gate arch fmt --base origin/main  # fast pre-push check
scripts/ci-local.sh --base origin/main            # full local CI parity
```

On macOS, `scripts/make_selfupdating_macos_app.sh` installs a self-updating dev `Spiteroom.app` launcher to `/Applications` (pass `--out-dir ~/Applications` for per-user).

## Branch & PR workflow

1. Confirm the GitHub issue is still actionable against current `main`.
2. Branch from `origin/main`: `feat/issue-NN-slug` or `fix/issue-NN-slug`.
3. Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `perf:`, `refactor:`, `docs:`, `test:`, `chore:`).
4. Test at the outermost affected surface — integration/E2E tests in `crates/*/tests/` for engine flows, CLI E2E in `crates/rpe-cli/tests/cli.rs` for CLI changes.
5. Open a PR into `main`, wait for `CI` and `PR gate` to pass, and **squash merge**.

PR descriptions are optional unless a `crates/<name>/src` change has no test changes in that crate, in which case add a `no-e2e: <reason>` line to the PR body. For local checks or the first push before a PR exists, pass `PR_BODY="no-e2e: <reason>"` (for example, `PR_BODY="no-e2e: docs-only" git push`) or `--pr-body-file`. `scripts/pr_gate.py` reports any other missing requirements (unwired `#[ignore]` suites, `CLAUDE.md` drift, version/changelog sync, or release-note reviews).

## Further reading

- [`AGENTS.md`](AGENTS.md) — rules for coding agents and parallel worktrees
- [`docs/TESTING.md`](docs/TESTING.md) — local CI modes, parity baselines, fixtures, scorers, stress harness
- [`docs/RELEASE_NOTES.md`](docs/RELEASE_NOTES.md) — user-visible changelog fragments and independent review workflow
- [`docs/RELEASING.md`](docs/RELEASING.md) — cutting SemVer releases (`vX.Y.Z`)
- [`documentation/README.md`](documentation/README.md) — architecture and render pipeline docs
