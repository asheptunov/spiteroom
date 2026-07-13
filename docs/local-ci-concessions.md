# Local CI concessions (things to revisit)

`scripts/ci-local.sh` mirrors the hosted GitHub Actions jobs so a full CI pass
can be reproduced without spending Actions minutes. Hosted CI runs on **Linux
only** (see `docs/TESTING.md` → Platforms), so on other dev platforms — notably
Windows, the primary dev box — the full run can't go fully green. This file
tracks those concessions so they're visible and we can retire them, rather than
re-discovering them each time an agent runs the gate.

Revisit-later idea: a **containerized / Dockerized local build** that runs the
jobs in the same Linux image hosted CI uses would erase most of the
platform-specific rows below in one move. Until then, a truly-green *full* run
means Linux (a Linux box, WSL, or letting hosted CI run it once billing is
restored); `--fast` + targeted jobs is the practical Windows pre-PR gate.

## Open concessions

| # | Job | Platform | Symptom | Current workaround | Real fix |
|---|-----|----------|---------|--------------------|----------|
| 1 | `transcripts` | Windows | The `.trycmd` golden fixtures are authored against the Linux binary name `rpe`; on Windows clap prints `rpe.exe`, which trycmd renders as `rpe[EXE]`, so the check fails (and `TRYCMD=overwrite` rewrites the fixtures to the `[EXE]` form, which must **not** be committed — it'd break Linux CI). | The job now restores `crates/rpe-cli/tests/cmd/` after its overwrite-and-diff so it never leaves the tree dirty; skip judging `transcripts` red on Windows. | Make the fixtures cross-platform (use trycmd's `[EXE]` placeholder so both `rpe` and `rpe.exe` normalize), or run transcripts in a Linux container. |
| 2 | `test` (coverage) | any | Job needs `cargo-llvm-cov`; when it's not installed the job is skip-as-fail. | `cargo install cargo-llvm-cov`, or accept the skip and rely on `cargo test` for the logic (coverage % is only gated in hosted CI). | Document install in bootstrap / provide it in the container image. |
| 3 | `deny` | any | Job needs `cargo-deny`; when it's not installed the job is skip-as-fail. | `cargo install cargo-deny`, or accept the skip (supply-chain gate still runs in hosted CI). | Same as #2 — bootstrap/container. |

## Resolved

_(none yet)_
