# Architecture budgets

**Why this exists.** `crates/rpe-gui/src/main.rs` was 17,919 lines when this
document was written. Reading it cost roughly 180k tokens, and it was read 1,193
times across recorded agent sessions — about 18% of all file-read volume and the
single largest driver of context cost in this repo. Every one of those reads also
re-sends the file on every subsequent request in the session until the next
compaction.

Increment 0 (below) has since moved that file's tests out to a sibling, leaving
it at 10,169 lines — still an order of magnitude over budget. Numbers elsewhere
in this document are stated as of *after* Increment 0 unless marked otherwise.

The file is a symptom. Nothing in the build or the review process ever pushed
back, so it grew for two years. This document defines the budgets that push
back, the enforcer that measures them, and the increments that pay off the
existing debt.

## The root cause is a build-system fact, not discipline

`crates/rpe-gui/Cargo.toml` declares `[[bin]]` and no `[lib]`:

```toml
[[bin]]
name = "rpe-gui"
path = "src/main.rs"
```

A binary target cannot be imported. So `crates/rpe-gui/tests/` **cannot exist** —
and it doesn't, while every other crate in the workspace has one. The only place
a GUI test can live is an inline `#[cfg(test)]` module, which is why `main.rs`
carried 7,753 lines of tests inside itself. Increment 0 moved them to a
`#[path]` sibling, which is the same compilation target — the constraint is
unchanged until Increment 1 adds the `[lib]`.

That single fact produces the rest:

- Tests must be inline, so the file is half tests.
- Helpers the tests need must be in the same file, so extraction is discouraged.
- `RpeApp` accumulates: 189 methods, 81 fields, 8,573 lines of `impl`.
- No target exists that a size check could even attach to.

Fixing the file without fixing the build fact just means it grows back. Adding a
`[lib]` target is therefore Increment 1, not an afterthought.

## Principles

Nine principles. Six are mechanically checked (P1–P6); three are review
judgement (P7–P9) and are stated here so review has something to cite.

### P1 — A type has a bounded surface *(enforced)*

No type may exceed **20 methods** or **400 lines of `impl`** across the whole
workspace.

Counted workspace-wide and summed across every `impl` block for the type, so
splitting `impl RpeApp` into two blocks — which `main.rs` already does — or
moving half of it into another file changes nothing. The only way to satisfy
this is to move behavior onto a different type that owns different data.

### P2 — A type has bounded state *(enforced)*

No type with more than 5 methods may exceed **15 fields**.

The method-count condition exempts plain data records (config structs, DTOs,
serde payloads), which legitimately have many fields and no behavior. A type
with both many fields and many methods is a god object; that is the target.

### P3 — Every crate exposes a library; `main.rs` is a launcher *(enforced)*

Every crate with a `[[bin]]` must also declare a `[lib]`, and each
`src/main.rs` must be **≤ 50 lines**: argument parsing and a call into the
library. Nothing else.

This is the principle that removes the root cause. It makes `crates/*/tests/`
possible for every crate, which makes inline tests unnecessary, which removes
the pressure that built `main.rs`.

### P4 — Tests live outside the file they test *(enforced)*

An inline `#[cfg(test)]` module may not exceed **200 lines**. Past that it moves
to a sibling `#[path]` file, or to `crates/<crate>/tests/` when the tests only
need the public API.

The `#[path]` form is the zero-risk move — the module still compiles into the
same target with the same privacy, so no test changes meaning:

```rust
#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
```

The sibling is named `<stem>_<modname>.rs`, so `render.rs`'s `mod tests` becomes
`render_tests.rs`. The module keeps whatever name it already had — `main.rs`'s
module is `mod smoke`, so its sibling is `main_smoke.rs`, not `main_tests.rs`.
Renaming it would break `AGENTS.md`'s cited `smoke::slider_description_is_complete`
and every `cargo test smoke::` filter.

Most of this repo's inline tests exercise private items, so `tests/` is not a
drop-in destination for them and `#[path]` is the default. That is not a
transitional state to be undone later: a sibling that reaches for a private item
stays a sibling permanently.

200 lines leaves room for the genuinely local unit test — a pure helper's edge
cases, where the round trip through a public API would obscure more than it
proves — while making "just add it to the bottom of the file" stop being free.

### P5 — A file is readable in one sitting *(enforced)*

**≤ 400 production lines** and **≤ 600 total lines** per `.rs` file.

Two numbers, because one number lets a file hide behind its test module or get
"fixed" by deleting tests. 80% of the workspace's 101 files already pass both.

**Test siblings carry their own budget: ≤ 1,000 lines.** Without this carve-out
P4 and P5 contradict each other — P4 orders every inline test module over 200
lines out to a sibling, and a flat 600-line cap then condemns the sibling P4 just
mandated. A file matching `*_tests.rs` / `*_smoke.rs` next to the module it tests
is measured against 1,000 lines instead, and is exempt from the 400-production
-line number (it has none). Past 1,000 it splits by area, the same way production
code does.

This is a real budget, not an exemption: Increment 0 lands three files over it —
`main_smoke.rs` (7,724), `render_tests.rs` (2,496), `mask_tests.rs` (1,388) —
and they are seeded into `[debt]` in Increment 1 along with everything else.

### P6 — Dependencies point one way and stay few *(enforced)*

Crate layering is fixed: `rpe-core` → `rpe-catalog` → {`rpe-cli`, `rpe-gui`},
with `rpe-update` and `rpe-ai` as leaves. No cycles, no upward edges. No crate
may depend on more than **8** other crates, workspace or external-direct.

### P7 — Complexity is bounded *(review + clippy)*

`clippy::too_many_lines` and `clippy::cognitive_complexity` at warn level. These
are `nursery`/`pedantic` lints and produce false positives, so they are not
denied — they exist to make a reviewer look, not to fail a build.

### P8 — GUI logic is testable headlessly *(review)*

Behavior that can be decided without a frame — filtering, sorting, keymap
resolution, export-path construction, state transitions — belongs in a function
that takes data and returns data, not in a method that takes `&mut egui::Ui`.
`egui_kittest` covers the rest.

### P9 — Debt is named, dated, and linked *(review)*

A budget violation that ships must appear in `arch-budget.toml`'s `[debt]` list
with an issue number. An unexplained entry is a review failure.

## Thresholds

Worst offender is stated **after Increment 0**, so the numbers match what the
enforcer will actually print on its first run.

| Budget | Limit | Worst after Increment 0 |
|---|---|---|
| Methods per type | 20 | `RpeApp` — 189 |
| `impl` lines per type | 400 | `RpeApp` — 8,573 |
| Fields per type (>5 methods) | 15 | `RpeApp` — 81 |
| Production lines per file | 400 | `main.rs` — 10,169 |
| Total lines per file | 600 | `main.rs` — 10,169 |
| Test sibling lines | 1,000 | `main_smoke.rs` — 7,724 |
| Inline test module lines | 200 | none — Increment 0 cleared these |
| `main.rs` lines | 50 | `rpe-gui` — 10,169 |
| Crate fan-out | 8 | within budget |

These are chosen so that ~80% of files and ~98% of types pass **today**. A
budget that fails everything is a budget nobody can act on; one that fails
nothing changes no behavior. Failing the worst fifth is the useful setting.

## The enforcer

**Not built yet — this section is the design, and Increment 1 implements it.**
Nothing described below exists on disk today; `tools/arch-budget/`,
`arch-budget.toml`, and `scripts/ci/jobs/arch.sh` are all Increment 1
deliverables. Until then the budgets above are review-cited, not machine-checked.

The plan: `tools/arch-budget/` — a small Rust binary that parses the workspace
with `syn` and checks P1–P6. Run it with `scripts/ci/jobs/arch.sh`, which
`scripts/ci-local.sh` will include in both `--fast` and the full job list.

Three decisions worth recording:

- **Rust, not Python.** `scripts/ci/python.sh`'s `require_python` degrades to
  exit 3 (BLOCKED, not failed) when python is missing, so a Python enforcer can
  silently not run. `cargo` is a hard prerequisite of this repo already.
- **Excluded from the workspace** (`[workspace] exclude`), so `cargo build
  --workspace` and `cargo test --workspace` don't compile it on every run and
  `syn` never enters the shipped dependency tree. The `arch` job runs `cargo fmt
  --check` and `cargo clippy` inside `tools/arch-budget` so the tool itself is
  still linted.
- **Not `cargo xtask`.** `.cargo/` is gitignored in this repo for the per-lane
  `target-dir` mechanism, so an xtask alias would not be tracked.

### The ratchet

The user directive was: *ratchet, but the refactor immediately follows.*

The ratchet separates **identity** from **magnitude**:

- **Identity** — which items are over budget — lives in `arch-budget.toml`'s
  `[debt].items` list. This list is **append-forbidden**: CI compares it against
  the merge base and fails if an entry was added. A new violation cannot be
  waived by editing the file, only by fixing the code.
- **Magnitude** — how far over — is recorded inline as a comment next to each
  entry and is allowed to shrink freely. It is documentation, not a gate;
  nothing has to be regenerated when a violation gets smaller.

Removing an entry is always allowed. That is the whole point.

## Increments

Thirteen increments, roughly 22–24 sessions. Each is one lane, one PR, and
deletes at least one `[debt]` entry.

**Increment 0 — out-of-line every inline test module over 200 lines.**
Workspace-wide: ~16,300 lines relocated across 15 files via `#[path]` siblings,
no `Cargo.toml` touched. `main.rs` goes 17,919 → 10,169 (−43%, ~78k tokens per
read). One session, trivial risk, no behavior touched. This lands *before* the
enforcer, so the enforcer's first run has a much shorter debt list.

The relocation is semantics-preserving, not byte-preserving: extraction dedented
each body one level, and the follow-up `cargo fmt --all` then rejoined lines that
fit the width once dedented — 40 net lines across 6 of the 15 files. The check
that matters is that the set of `#[test]` names is identical before and after
(947 both ways), which it is.

**Increment 0 relocates the file-size debt; it does not retire it.** Before, 11
of 15 files were over the 600-line budget. After, 11 production files are still
over 600 and 3 siblings are over the 1,000-line sibling budget. The win is real
but narrow: it is a −43% cut to the single worst context cost in the repo, and it
shortens the enforcer's first debt list. It is not the decomposition. That is
Increments 1–13, and none of the 81 fields have moved yet.

**Increment 1 — give `rpe-gui` a `[lib]`, reduce `main.rs` to a launcher.**
Removes the root cause. `crates/rpe-gui/tests/` becomes possible, and the
Increment 0 sibling files that only need the public API can move there.
Enforcer + `arch-budget.toml` land here, with the remaining debt seeded and
issue-linked.

**Increments 2–10 — decompose `RpeApp`'s 81 fields into owned sub-states.** The
field list already clusters cleanly, and each cluster has a matching method
group in the 189:

| # | Sub-state | Fields | Notes |
|---|---|---|---|
| 2 | `UpdateFlow` | 8 | cleanest seam; `update_check.rs`/`update_install.rs` already exist |
| 3 | `ExportFlow` | 2 | small, proves the pattern on a second seam |
| 4 | `SettingsFlow` | 5 | `settings.rs`/`keymap.rs` already exist |
| 5 | `ImportFlow` | 7 | `import.rs` already exists |
| 6 | `ToolState` | 5 | crop/mask/subject; `crop.rs`/`subject_select.rs` exist |
| 7 | `LibraryBrowse` | 15 | filter/sort/group/tag |
| 8 | `DevelopEdit` | 15 | working settings, history, snapshots, versions |
| 9 | `PreviewState` | ~20 | **largest merge hazard — schedule solo** |
| 10 | `Overlays` | 5 | status, integrity, tags, delete prompt |

**Increments 11–13 — the other over-budget files:** `rpe-core/src/render.rs`
(5,142), `rpe-catalog/src/store.rs` (2,222), `rpe-core/src/{mask,develop}.rs`
(2,066 / 2,010).

### Risk

The realistic failure mode is **stalling at increment 3**, not gaming the
budgets — a half-decomposed `RpeApp` is worse than either end state. Mitigation:
file increments 1–13 as numbered issues *before* the enforcer merges, so the
`[debt]` entries point at real tracked work rather than at nothing.

Increment 9 is the one to be careful with. It touches the most-edited state in
the app and will conflict with any concurrent develop-mode lane; run it alone.

## Judgement calls

Two, recorded because they were decided rather than derived:

- **`rpe-gui` stays exempt from the ≥80% diff-coverage gate.** Increment 1 makes
  the crate's code coverable for the first time, which would otherwise turn a
  refactor into a test-writing project. Revisit after increment 10, when there
  is something coherent to cover.
- **400 production lines and 20 methods**, not 300/15. 300/15 fails roughly a
  third of the workspace and turns unrelated PRs into budget arguments.
