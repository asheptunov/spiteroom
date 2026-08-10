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

**Context cost is how the problem became visible, not why it matters.** Token
volume is easy to measure, so it is what surfaced first — but it is the least of
the four costs the next section documents, and a plan that optimizes for it
would pick the wrong increments in the wrong order. The budgets exist to force
decomposition; the *reason* to decompose is that `RpeApp`'s 81 flat fields
encode invariants the compiler cannot see, and that has already shipped bugs.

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
unchanged until Increment 1b adds the `[lib]`.

That single fact produces the rest:

- Tests must be inline, so the file is half tests.
- Helpers the tests need must be in the same file, so extraction is discouraged.
- `RpeApp` accumulates: 189 methods, 81 fields, 7,809 lines of `impl`.
- No target exists that a size check could even attach to.

Fixing the file without fixing the build fact just means it grows back. Adding a
`[lib]` target is therefore Increment 1b, not an afterthought.

## What the 81 fields already cost

Four costs, in descending order of how much they hurt. Every claim below is
sourced; none of it is projected harm.

### 1. Two shipped bugs, both still only prevented by discipline

**#245 — masking stayed live behind a before/after comparison.** Entering any
comparison shell left `mask_edit` alive, so the coverage overlay and gradient
handles drew over the *before* image and "a primary drag still edited masks the
user couldn't see." `mask_edit` and `before_after` are separate fields with
nothing relating them, and the issue names three independent leak paths.

**`4958a84` — undo/redo inside crop mode wrote a stale rect back.** `working.crop`
and `crop_edit.crop` are two copies of one fact; undo mutated the first while an
open overlay held the second. The fix created `sync_crop_edit`, whose own doc
comment states the failure mode (`main.rs:2513`).

Both were fixed by **adding a manual reset call**, not by making the bad state
unrepresentable. That distinction is the whole argument: `git log -S` shows the
`sync_crop_edit`/`sync_mask_edit` pair being re-added by every later feature that
opened a new mutation path — history restore (`2c7bc36`), snapshots (`4349f6f`),
versions (`3a90024`), and again in unmerged presets work (`83259e6`). A fix that
must be reapplied per feature is a recurring tax, not a fix.

### 2. Invariants written as prose instead of types

Eleven field doc-comments instruct a human to remember something a type could
enforce — *"kept in sync with edits"* (`main.rs:445`), *"refreshed alongside
`assets`"* (`:449`), *"must not carry unsubmitted text over"* (`:468`), *"reset
whenever the active Develop version changes"* (`:513`), *"kept synchronized with
the canvas-owning crop and mask sessions"* (`:545`). Restoring them costs **36
hand-placed reset calls across 19 methods**; `reload_assets` alone is called from
9 methods, and `sync_working` clears 9 fields by hand on every photo switch.

`set_develop_tool_mode` ends in a `debug_assert!` (`main.rs:2545`) enumerating
the **4 legal combinations out of 16** for `(develop_tool_mode, crop_edit,
mask_edit)` — a runtime check doing a sum type's job. It is already bypassed:
`enter_crop_mode` (`main.rs:6326`) sets `mask_edit = None` directly, around both
the setter and the assertion.

The tax compounds. Commit `24213b7` added one field (`tag_suggestion_index`) and
had to extend an existing reset block to keep it honest. Open issue **#347**
proposes a cached Library view model with a *twelfth* manual invariant, listing
its invalidation set exhaustively in prose — and its own header records that
review caught that set being wrong in a way that would have made the app
*slower*. A human enumerating an invalidation set over `RpeApp` got it wrong
before a line was written.

### 3. The borrow checker charges rent, per frame

Rust cannot prove two field sets are disjoint across a `&mut self` call, so the
code clones to escape the borrow. Thirteen comments in `main.rs` document doing
exactly this; `main.rs:956` says it outright — "rather than fighting the borrow
checker."

- `stage_working` (`main.rs:3131`) clones `DevelopSettings` on **every develop
  edit**. That type ends in `masks: Vec<Mask>` → `Vec<MaskComponent>` →
  `Brush { strokes: Vec<BrushStroke> }`, so it deep-copies every brush stroke the
  user has ever painted. Three more sites do the same (`:2278`, `:2456`, `:2493`).
- `main.rs:5083` clones a ~7 MB RGBA preview buffer every frame the clipping
  overlay is visible.
- `main.rs:4205` and `:5427` allocate a `PathBuf` (and a `String`) per visible
  asset per frame — discarding `visible_assets_ordered`'s deliberate no-clone
  design (`main.rs:1760`) with an explicit `drop(visible)`.
- `history_versions_controls` (`:8626`) and `snapshot_versions_controls` (`:8683`)
  clone whole `Vec`s of `DevelopSettings`-bearing entries per frame, though their
  loops read only `id`/`label`/`created_at`. Their sibling
  `version_picker_controls` (`:8504`) was hand-optimized to avoid precisely this
  and documents why. **The mitigation does not generalize** — it has to be
  rediscovered per method, and twice it wasn't.

Notably *not* supported: the claim that these methods are tangled. The widest
`&mut self` method touches 19 of 81 fields; the three longest touch 14, 7, and 7.
Field sets are small and coherent. The problem is that the compiler cannot see
they are disjoint, not that the code reaches everywhere.

### 4. Testability, including two places where shipped code ≠ tested code

`cfg(not(test))` appears **exactly twice in the entire crate**, both in `main.rs`
(`:7508` update feed, `:7670` keymap save). The released binary runs different
code than the test binary, because the update endpoint and the keymap save path
cannot be injected into an 81-field struct without rewriting its constructor.
Those forks are propped up by two `#[cfg(test)]` *fields* (`keymap_path`,
`update_feed_base_url`) and two `#[cfg(test)]` methods (`visible_items`,
`visible_sections`) — eight `#[cfg(test)]` sites in production code, serving
three call sites. For contrast, the seven `#[cfg(test)]` items in the crate's
already-decomposed modules are all additive fixtures; **none forks behavior**.

The setup cost is measurable against the crate's own decomposed modules:

| Test target | Tests | Median code lines | Median lines before first assert |
|---|---|---|---|
| `settings.rs` | 18 | 3.0 | 2.0 |
| `crop_tests.rs` | 30 | 7.5 | 2.0 |
| `keymap_tests.rs` | 28 | 12.0 | 2.5 |
| `main_smoke.rs` (`RpeApp`) | 236 | **19.5** | **8.0** |

Same crate, same framework, same authors: a test against a decomposed module is
**2.6–6.5× shorter**. Across `main_smoke.rs`, **82.5% of test lines are setup**
(4,208 of 5,098), and 204 of 236 tests build a full `RpeApp` — with an in-memory
SQLite catalog — to assert things like "adding a blank tag is a no-op". Fourteen
tests spin up catalog + app + session purely to reach
`rpe_catalog::group_ids_ordered`, which is already pure and in another crate.

And **15,147 lines of `rpe-gui` production code sit under no line-coverage gate
at all** (`scripts/ci/jobs/test.sh:26` excludes the crate; 10,166 of those lines
are `main.rs`). That cannot change while the crate is a `[[bin]]`, and it cannot
become a `[lib]` while `RpeApp` and its 189 methods are private items in
`main.rs`.

There is one clean negative result worth recording: **no test is skipped,
ignored, or commented out** anywhere in the crate. The damage is not missing
tests. It is the price of the tests that exist.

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
"fixed" by deleting tests. 78% of the workspace's 86 `crates/*/src` files
already pass both.

**Test siblings carry their own budget: ≤ 1,000 lines.** Without this carve-out
P4 and P5 contradict each other — P4 orders every inline test module over 200
lines out to a sibling, and a flat 600-line cap then condemns the sibling P4 just
mandated. A file matching `*_tests.rs` / `*_smoke.rs` next to the module it tests
is measured against 1,000 lines instead, and is exempt from the 400-production
-line number (it has none). Past 1,000 it splits by area, the same way production
code does.

This is a real budget, not an exemption: Increment 0 lands three files over it —
`main_smoke.rs` (7,724), `render_tests.rs` (2,496), `mask_tests.rs` (1,388) —
and they are seeded into `[[debt]]` in Increment 1a along with everything else.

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

A budget violation that ships must appear in `arch-budget.toml`'s `[[debt]]`
list with an issue number. An unexplained entry is a review failure.

## Thresholds

Every number in the right-hand column is what the enforcer actually printed on
its first run, after Increment 0. The counts in the row are the number of
`[[debt]]` entries that budget produced.

| Budget | Limit | Entries | Worst offender |
|---|---|---|---|
| Methods per type | 20 | 2 | `rpe-gui::RpeApp` — 189 |
| `impl` lines per type | 400 | 2 | `rpe-gui::RpeApp` — 7,809 |
| Fields per type (>5 methods) | 15 | 2 | `rpe-gui::RpeApp` — 81 |
| Production lines per file | 400 | 16 | `rpe-gui/src/main.rs` — 10,169 |
| Total lines per file | 600 | 14 | `rpe-gui/src/main.rs` — 10,169 |
| Test sibling lines | 1,000 | 3 | `main_smoke.rs` — 7,724 |
| Inline test module lines | 200 | 0 | none — Increment 0 cleared these |
| `main.rs` lines | 50 | 2 | `rpe-gui` — 10,169 |
| Crate fan-out | 8 | 3 | `rpe-gui` — 15 direct deps |
| Crate missing `[lib]` | — | 2 | `rpe-gui`, `rpe-cli` |
| Crate layering | — | 0 | clean |

**46 entries in total.** That fails 19 of 86 files and 3 of 301 types — ~78% of
files and ~99% of types pass today. A budget that fails everything is a budget
nobody can act on; one that fails nothing changes no behavior. Failing the worst
fifth is the useful setting.

Three of those findings this document did not predict, and they are worth
naming because the plan above was written without them:

- **`rpe-cli` is a second missing-`[lib]` crate**, with a 1,401-line `main.rs`.
  Everything the "root cause is a build-system fact" section says about
  `rpe-gui` is true of it too, at a seventh the scale.
- **`rpe-catalog::Catalog` is a second god object** — 71 methods, 1,744 `impl`
  lines. Smaller than `RpeApp` and it is not the one that shipped bugs, but it
  is the same shape.
- **`rpe-core::DevelopSettings` carries 20 fields.** That is the type
  `stage_working` deep-clones on every develop edit (cost #3 above), so its
  width and that clone are the same problem seen twice.

These are tracked in #400 (long tail), #397 (`store.rs`), and #398
(`develop.rs`) rather than folded into the `RpeApp` increments.

## The enforcer

`tools/arch-budget/` is a small Rust binary that parses the workspace with `syn`
and checks P1–P6 against `arch-budget.toml`. `scripts/ci/jobs/arch.sh` runs it,
and `scripts/ci-local.sh` includes `arch` in both `--fast` and the full job list.

```bash
scripts/ci-local.sh arch --base origin/main   # what CI runs
cargo run --manifest-path tools/arch-budget/Cargo.toml   # just the check
cargo run --manifest-path tools/arch-budget/Cargo.toml -- --fix --issue 373
```

`--fix` rewrites the `[[debt]]` list to exactly the violations that exist now,
preserving each surviving entry's issue number. It is how you clear a stale
entry after a refactor; it cannot be used to waive a new one, because the
append-forbidden check below reads the merge base, not the working tree.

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

### What the checker actually counts

Four judgement calls, recorded because they decide whether a number is
trustworthy:

- **Trait impls count toward a type's method and `impl`-line totals.** A god
  object must not be able to hide inside `impl eframe::App for RpeApp`.
- **A type's "fields" for P2 are its struct fields; for an enum it is the
  widest variant's payload.** P2 is about how much loose state one *value*
  carries, not how many shapes it can take.
- **A file is a test sibling only if some `#[cfg(test)] #[path = "…"] mod …;`
  actually points at it.** Naming a production file `foo_tests.rs` does not buy
  it the 1,000-line budget.
- **A type name defined twice in one crate is skipped, not guessed.** The
  checker is syntactic — no name resolution — so an ambiguous key would produce
  a number nobody can act on. Skipping is reported, not silent.

`#[cfg(test)]` code is excluded from type and production-line counts;
`#[cfg(not(test))]` is not, since that is the production-only fork P4 exists to
surface.

### The ratchet

The user directive was: *ratchet, but the refactor immediately follows.*

The ratchet separates **identity** from **magnitude**:

- **Identity** — which items are over budget — is the set of `id` strings in
  `arch-budget.toml`'s `[[debt]]` entries. An `id` never embeds a count, a line
  number, or a platform path separator, so it is stable across machines and
  across a violation getting better or worse.
- **Magnitude** — how far over — is each entry's `note`. It is documentation,
  not a gate; nothing has to be regenerated when a violation shrinks.

```toml
[[debt]]
id = "type-fields:rpe-gui::RpeApp"
issue = 373
note = "81 fields / 15 (crates/rpe-gui/src/main.rs)"
```

`issue` is required (P9). An entry pointing at nothing is a review failure, so
the checker rejects `issue = 0` rather than letting it default.

Three failures, deliberately distinct:

| Failure | Means | Fix |
|---|---|---|
| **new** | a violation the code just introduced, not in the file | fix the code |
| **appended** | a violation that *is* in the file but was not there at the merge base | remove it; fix the code |
| **stale** | an entry whose violation no longer exists | delete the entry (`--fix`) |

**"appended" is the check that gives the ratchet teeth.** Without it, "new"
alone is trivially defeated: introduce the violation and waive it in the same
commit. So the debt list is compared against `git show <merge-base>:
arch-budget.toml`, not against the working tree. Removing an entry is always
allowed. That is the whole point.

**"stale" fails the build too**, which is the one surprising choice here. A PR
that happens to fix an unrelated violation goes red until it deletes the entry —
a one-line change, or `--fix`. The alternative is a debt list that only ever
describes the past.

**Moving code does not dodge the ratchet, and that is deliberate.** An `id`
embeds a path, so relocating 10,000 lines from `main.rs` into a new `app.rs`
clears `file-total-lines:…/main.rs` as *stale* and raises
`file-total-lines:…/app.rs` as *new* — which cannot be waived. The increments
that move large amounts of code (1b especially) therefore have to land the
split, not the move: every file they create must come in under 600 lines.
Sequencing helps — #387–#395 shrink `RpeApp` before #386 relocates what is left
— but there is no arrangement in which a bulk `git mv` passes. There is no
override flag, on purpose; the escape hatch is to make the code smaller.

## Increments

Thirteen increments, roughly 22–24 sessions. Each is one lane, one PR, and
deletes at least one `[[debt]]` entry.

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

**Increment 1a — the enforcer.** `tools/arch-budget/`, `arch-budget.toml`
seeded with the debt that exists after Increment 0, and the `arch` job wired
into `scripts/ci-local.sh`. Split out of Increment 1 and landed first, on
purpose: until it exists, this document describes budgets that nothing checks,
and every PR that lands in the meantime can add debt for free. It touches no
production Rust.

**Increment 1b — give `rpe-gui` a `[lib]`, reduce `main.rs` to a launcher.**
Removes the root cause. `crates/rpe-gui/tests/` becomes possible, and the
Increment 0 sibling files that only need the public API can move there. This is
the first increment that deletes `[[debt]]` entries rather than recording them —
five of them (#386).

**It cannot be done as a bulk move**, for the reason the ratchet section gives:
relocating `main.rs` wholesale into `lib.rs` just moves the violation to a new
path, where it counts as *new* and cannot be waived. Either run it after
#387–#395 have shrunk `RpeApp`, or land it as a real split into files that are
each under 600 lines.

**Increments 2–10 — make each documented invariant unrepresentable.**

Ordering is by **which unenforced invariant is costing the most**, not by field
count and not by which seam is easiest. An earlier draft of this plan ordered by
size and led with `UpdateFlow` because it was the cleanest cut; that optimizes
for the metric that is easiest to measure rather than the harm that is actually
being done. The two clusters that have already shipped bugs now come first, and
the largest cluster comes last.

Every increment names the *specific artifact it deletes*. Line count is a
side effect. If an increment lands and its artifact is still there, it did not
succeed, however many lines moved.

| # | Sub-state | Fields | Deletes | Why here |
|---|---|---|---|---|
| 2 | `TagInput` | 4 | the 3-line reset block, `24213b7`'s tax | Cheapest real invariant — proves the pattern in one session. `tag_input` becomes unreadable except for the asset that owns it, and the autocomplete filter becomes a pure fn that needs no kittest harness. |
| 3 | `CanvasMode` | 4 | `debug_assert!` at `main.rs:2545`, the bypass at `:6326` | Collapses `develop_tool_mode` + `crop_edit` + `mask_edit` + `before_after` into one enum. **Makes #245 unrepresentable** — you cannot be masking and comparing at once if they are variants. 4 legal states of 16 becomes 4 of 4. |
| 4 | `SettingsFlow` + `UpdateFlow` | 13 | **both `cfg(not(test))` forks**, all 4 `#[cfg(test)]` fields/methods | After this the shipped binary and the tested binary run the same code. Sequenced early because every later increment's tests inherit the confidence. `settings.rs`/`keymap.rs`/`update_check.rs` already exist. |
| 5 | `ImportFlow` | 7 | the `take()`/put-back dance at `:6419`–`:6660` | Also unifies three different coping strategies for one problem (`import_overlay` takes, `export_dialog` and `settings_overlay` each clone per frame). |
| 6 | `ExportFlow` + `Overlays` | 7 | 2 per-frame overlay clones | Mop-up of the small independent flows; low risk, keeps momentum between the two large increments. |
| 7 | `LibraryBrowse` | 15 | `:4205` + `:5427` per-frame `PathBuf`/`String` churn | **Must land before #347.** #347 wants a cached view model with a manual `invalidate_view()`; if the cache lives inside the type that owns its inputs it is invalidated by construction, and the twelfth hand-maintained invariant never exists. Doing these in the other order adds the debt this epic is paying off. |
| 8–9 | `DevelopVersionState` | 15 | `sync_working`'s 9-field clear, the duplicated block in `finish_version_change`, the `sync_crop_edit`/`sync_mask_edit` call pairs | The `4958a84` cluster. Two increments because it is the most-edited state in the app. **Run solo** — it conflicts with any concurrent develop-mode lane. |
| 10 | `PreviewState` | ~20 | the ~7 MB/frame clone at `:5083`, the `Vec<DevelopSettings>` clones at `:8626`/`:8683` | Largest and last: by here the surrounding state is already owned elsewhere, so the borrow conflicts that force these clones have mostly dissolved on their own. |

Field counts are the intended grouping, not a measured partition — the exact
membership of the two largest clusters gets settled when their increment is
planned, and a few fields (`session`, `images`) stay on the root type because
everything genuinely needs them. Treat the counts as ±2.

**Increments 11–13 — the other over-budget files**, at their post-Increment-0
sizes: `rpe-core/src/render.rs` (2,643 + a 2,496-line sibling, #396),
`rpe-catalog/src/store.rs` (2,222, and `Catalog`'s 71 methods / 1,744 `impl`
lines, #397), `rpe-core/src/{mask,develop}.rs` (675 + a 1,388-line sibling /
1,031, plus `DevelopSettings`'s 20 fields, #398).

**The long tail (#400)** is everything the enforcer found that no increment
above claims: nine more over-budget files, `rpe-cli`'s missing `[lib]`, and the
three crate fan-out failures. It is a bucket, not a sprint — 25 of the 46
`[[debt]]` entries point at it, and each can be cleared on its own.

### Risk

The realistic failure mode is **stalling midway**, not gaming the budgets — a
half-decomposed `RpeApp` is worse than either end state.

Two mitigations. File increments 1–13 as numbered issues *before* the enforcer
merges, so the `[[debt]]` entries point at tracked work rather than at nothing —
done: #385–#400, and every one of the 46 entries names one of them. And
note that the ordering above is itself a hedge: increments 2–5 are the cheap ones
*and* the ones that delete a shipped-bug class or a `cfg(not(test))` fork, so a
run that stalls after increment 5 has still retired both live bug classes and
both behavior forks. A stall is then an unfinished refactor rather than a
regression.

Increments 8–10 are the ones to be careful with. They touch the most-edited
state in the app; run each alone, in its own lane.

## Judgement calls

Two, recorded because they were decided rather than derived:

- **`rpe-gui` stays exempt from the ≥80% diff-coverage gate.** Increment 1b makes
  the crate's code coverable for the first time, which would otherwise turn a
  refactor into a test-writing project. Revisit after increment 10, when there
  is something coherent to cover.
- **400 production lines and 20 methods**, not 300/15. 300/15 fails roughly a
  third of the workspace and turns unrelated PRs into budget arguments.
