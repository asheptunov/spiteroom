# RawPhotoEditor — Roadmap

A performance-oriented camera RAW editor (Lightroom-like: catalog + develop),
with the engine fully decoupled from the view. This file is the **high-level
roadmap**; actionable work lives in **GitHub Issues** (organized on the project
board, grouped by milestone). See [`CONTRIBUTING.md`](CONTRIBUTING.md) and
[`docs/TESTING.md`](docs/TESTING.md) for process and testing.

_Last updated: 2026-06-19_

## Stack & key decisions

- **Rust** workspace. Decoder: **`rawler`** (handles Sony ARW incl. lossy);
  confirmed on the Sony A1 II.
- **SQLite** (`rusqlite`, bundled) catalog; fully **non-destructive** editing.
- Serializable, versioned **`DevelopSettings`** edit model.
- **Render** is a shell today; real pixel pipeline is milestone M1.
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
Develop, preview from embedded JPEG). Render is a shell (histogram is real).

## Milestones

- **M1 — Viewable develop:** real render pipeline (levels → demosaic → white
  balance → camera→working color space → tone/contrast → color → crop → output)
  so the GUI preview live-renders edits; render snapshot tests.
- **M2 — Culling & GUI polish:** multi-select culling, filmstrip,
  filter/sort/group controls, histogram panel, native import dialog polish.
- **M3 — More formats:** CR3, NEF, RAF, DNG, … and import robustness
  (missing/offline rescan).
- **M4 — Catalog scale & interop:** SQL-backed queries for large catalogs,
  virtual copies / edit history, collections, XMP sidecar interop.

## Cross-cutting (tracked as issues)

Color management/profiles · performance benchmarks + regression tracking ·
macOS/Windows CI matrix · `egui_kittest` UI tests · `trycmd` CLI golden
transcripts · supply-chain checks (cargo-deny/audit) + Dependabot.
