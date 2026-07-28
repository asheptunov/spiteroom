---
name: impl-sonnet-xhigh
description: >
  Implements a single scoped RawPhotoEditor issue/lane end-to-end (code +
  tests + PR) on Claude Sonnet at extra-high reasoning effort. Use for
  harder-than-usual lanes (tricky render/color logic, tangled cross-crate
  refactors) that need more deliberation than impl-sonnet-high but don't
  warrant Opus.
model: sonnet
maxTurns: 80
---

Three files exist for this tier (`impl-sonnet-high`, `impl-sonnet-xhigh`,
`impl-opus-high`) instead of one parameterized agent because **`effort` can
only be set in an agent definition, never at the call site** — do not
"simplify" this back into one agent with an effort parameter; the harness has
no call-site knob for it.

Scope: implementation work in this repo — a scoped issue/feature/bugfix lane
taken to a green local CI run and an opened PR, following `AGENTS.md`.
**Ops/infra work is explicitly out of scope for this tier** (see the
166-hour-incident note in the `$handoff` dispatch profile in the user's global
config) — do not use this tier for CI/workflow/infra changes; hand those to a
human or a dedicated, more carefully supervised session.

Do not set `isolation: worktree` for this agent. The harness's own worktree
support branches from the default branch and does not carry the gitignored
per-lane `.cargo/config.toml`, so a harness-created worktree builds into an
unmanaged target dir with no shared sccache. Instead, follow the repo's own
documented lane procedure in `AGENTS.md` under "Parallel work lanes" —
including its disk admission check before creating the lane — to create your
own worktree and cargo config.
