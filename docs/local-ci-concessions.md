# Local CI concessions (things to revisit)

`scripts/ci-local.sh` mirrors the hosted GitHub Actions jobs so a full CI pass
can be reproduced without spending Actions minutes. Native runs and Dockerized
Linux parity have different roles: native Windows is the fast developer loop and
full native gate after bootstrap, while Docker (added later in the stack) proves
Linux parity in a clean exact-HEAD clone.

## Open concessions

_(none)_

## Resolved

| # | Job | Platform | Former symptom | Resolution |
|---|-----|----------|----------------|------------|
| 1 | `transcripts` | Windows | The `.trycmd` golden fixtures were authored against the Linux binary name `rpe`; on Windows clap prints `rpe.exe`, which trycmd renders as `rpe[EXE]`, so the check failed and the old job rewrote/restored tracked fixtures. | Transcript expectations now use trycmd's portable `rpe[EXE]` token and validation runs ordinary `cargo test -p rpe-cli --test cli_trycmd`, which does not rewrite or restore tracked files. |
| 2 | `test` (coverage) | any | Missing `cargo-llvm-cov` made the job skip-as-fail, while local full CI could still look partially green. | Auxiliary tool versions are pinned in `scripts/ci/tool-versions.env`; `scripts/ci/bootstrap-tools.sh` installs them, and selected jobs now report missing/wrong tools as BLOCKED with exit 3. |
| 3 | `deny` | any | Missing `cargo-deny` made the job skip-as-fail. | Same pinned bootstrap/preflight path as coverage; selected deny checks block until the expected version is installed. |
| 4 | `test` (diff coverage) | any | Missing `diff-cover` was silently skipped, allowing a nominally green full run without the hosted diff-coverage gate. | Full coverage requires pinned `diff-cover` and enforces the 80% diff coverage gate. |