# RawPhotoEditor — Roadmap

A performance-oriented camera RAW editor (Lightroom-like: catalog + develop),
with the engine fully decoupled from the view. This file is the **high-level
roadmap**; actionable work lives in **GitHub Issues** (organized on the project
board, grouped by milestone). See [`CONTRIBUTING.md`](CONTRIBUTING.md) and
[`docs/TESTING.md`](docs/TESTING.md) for process and testing; for a 10K-ft view
of the codebase see [`documentation/`](documentation/).

_Last updated: 2026-07-04_

## Stack & key decisions

- **Rust** workspace. Decoder: **`rawler`** (handles Sony ARW incl. lossy);
  confirmed on the Sony A1 II.
- **SQLite** (`rusqlite`, bundled) catalog; fully **non-destructive** editing.
- Serializable, versioned **`DevelopSettings`** edit model.
- **Render** produces a real sRGB image (levels → WB → demosaic → color → output,
  parallel CPU); tone/color/geometry stages are landing incrementally (M1).
- GUI: **egui/eframe**; native file picker via `rfd` (Win/Mac) / `zenity` (Linux).

## Architecture

```
crates/
  rpe-core      RAW decode, view-agnostic metadata, develop (edit) model,
                embedded preview extraction, render pipeline seam (shell).
  rpe-catalog   SQLite catalog, import (parallel + dedup), culling,
                query/sort/group, headless Session/Module state.
  rpe-cli       `rpe` binary — headless driver / E2E surface.
  rpe-gui       `rpe-gui` (egui) — Library grid + Develop pane over the Session.
```

## Current status

Working end-to-end: ARW decode + metadata, non-destructive develop model,
SQLite catalog with parallel import + duplicate detection, culling
(stars/flags/labels/tags/notes), filter/sort/group, a CLI, and a GUI (Library +
Develop). The **render pipeline is real** — it develops the Bayer mosaic to an
sRGB image (`rpe render --out preview.png`); exposure/WB respond today, finer
tone/color/geometry are in progress. The **GUI Develop pane live-renders**
through the engine on a background thread — edits update the preview as sliders
move. Full tone/color/geometry and render snapshot tests remain (M1).

## Milestones

- **M1 — Viewable develop:** real render pipeline (levels → demosaic → white
  balance → camera→working color space → tone/contrast → color → crop → output)
  so the GUI preview live-renders edits; render snapshot tests. _In progress:_
  core pipeline + CLI PNG output + GUI live preview + full tone/color (contrast,
  hi/sh/wh/bl, vibrance/saturation, temperature/tint WB) landed; remaining:
  crop/geometry, render snapshot tests.
- **M2 — Culling & GUI polish:** multi-select culling, filmstrip,
  filter/sort/group controls, histogram panel, native import dialog polish.
- **M3 — More formats:** CR3, NEF, RAF, DNG, … and import robustness
  (missing/offline rescan). _Phase A (format enablement) landed:_ import now
  recognizes every format the decoder backend supports (CR2/CR3, NEF, RAF, DNG,
  ORF, RW2, …), and the demosaic is generalized beyond 2×2 Bayer to arbitrary
  CFA repeats (6×6 X-Trans), with a `can-catalog` vs `can-fully-render`
  capability split (`ImageMetadata::is_renderable`). _Phase B (import
  robustness) landed:_ `rescan` flags missing/recovered originals, `relink`
  re-points moved/renamed files by content hash (`rpe rescan` / `rpe relink`),
  and import is hardened against corrupt/partial/unreadable files — decoder
  panics are contained per file (`ImportReport::failed`), and subsampled
  sRAW/linear files (`cpp != 1`) are imported as preview-only instead of fed to
  the demosaic. _Roll files (#24) landed:_ multi-frame burst CR3s unpack into
  one asset per frame (`frame_index`, schema v1 via `PRAGMA user_version`) with
  a selectable import policy (`--rolls unpack|first|skip`, GUI dropdown),
  verified in CI against a constructed 3-frame R6 II roll fixture
  (`samples/SOURCES.md`). Remaining: deeper
  per-format validation against real fixtures (color matrix / WB / levels,
  linear DNG).
- **M4 — Catalog scale & interop:** SQL-backed queries for large catalogs,
  virtual copies / edit history, collections, XMP sidecar interop.
- **M5 — Import revamp (Lightroom-style):** _Phase 1 (#67) landed:_ the
  top-bar path field is replaced by an **import dialog** — scan a source
  folder (engine `scan_dir`, discovery without hashing), pick photos in a
  checkable thumbnail grid (already-catalogued files gray out), and import
  the checked subset (`import_files`) with per-import options (roll-burst
  unpack/first/skip, include subfolders). _Phase 2 (#68) landed:_ import runs
  in the **background** — probing/hashing on a worker thread (`probe_files`,
  cancelable between files), inserts folded in on the UI thread
  (`insert_probed`, SQLite stays single-writer) so the library fills in live —
  with a shared top-bar task strip (n/total bar + Cancel; groundwork for #60).
  _Phase 3 (#69) landed:_ **Copy** file handling (Lightroom's Add vs Copy) —
  the dialog and `rpe import --copy-to <dir> [--flat]` copy into dated
  `YYYY/YYYY-MM-DD/` folders (capture date), verify each copy by re-hash,
  never overwrite (suffix on clash), and point at — rather than re-copy —
  bytes the library already holds. Move (copy + delete source) stays
  deferred until Copy is field-trusted.

## Cross-cutting (tracked as issues)

Color management/profiles · performance benchmarks + regression tracking ·
macOS/Windows CI matrix · `egui_kittest` UI tests · `trycmd` CLI golden
transcripts · supply-chain checks (cargo-deny/audit) + Dependabot.
