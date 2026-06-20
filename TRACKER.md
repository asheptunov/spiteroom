# RawPhotoEditor — Tracker

A performance-oriented camera RAW editor. The engine is fully decoupled from any
view so a GUI can be layered on later; for now the `rpe` CLI is the reference
"view" and our end-to-end test surface.

_Last updated: 2026-06-19_

## Stack & key decisions

- **Language: Rust** (workspace). Chosen for performance + the `rawler` crate
  (the `dnglab` decoder), which handles Sony ARW incl. lossy compression.
- **Decoder: `rawler` 0.7** — confirmed working on the Sony A1 II (ILCE-1M2).
- **Persistence: SQLite** via `rusqlite` (bundled, no system deps). Fully
  **non-destructive**: originals are never modified; edits + cull state live in
  the catalog DB.
- **Edit model: serializable `DevelopSettings`**, every field defaulting to
  identity, versioned schema (v1).
- **Render: shell pipeline** with declared stages (implemented vs. planned) and
  a real histogram. Real pixel math is the next big build-out.
- Build artifacts redirected to the native Linux fs (`~/.cache/rpe-target`)
  because the source lives on the Windows mount (`/mnt/c`) under WSL.

## Portability

Target platforms: **macOS and Windows** (primary), Linux (nice-to-have). The
stack is cross-platform with no platform-specific code paths except the native
file picker:

- Pure-Rust / vendored deps everywhere: `rawler`, `rusqlite` (bundled SQLite),
  `eframe`/`egui`, `rayon`, `image`. No system libraries required to build on
  macOS/Windows.
- **File picker:** `rfd` (native Win32/Cocoa) on macOS/Windows — added as a
  `cfg(not(target_os = "linux"))` dependency so Linux never builds it. On Linux
  we shell out to `zenity` (works under WSLg; no `libgtk-3-dev`/portal needed),
  with the manual path field as a universal fallback.
- The WSL-only `target-dir` redirect lives in `.cargo/config.toml`, which is
  **gitignored** so fresh checkouts on macOS/Windows build with defaults.

## Architecture

```
crates/
  rpe-core      RAW decode + view-agnostic metadata, develop (edit) model,
                embedded preview extraction, render pipeline seam (shell).
  rpe-catalog   Catalog of assets, SQLite store, import (parallel + dedup),
                culling, query/sort/group, headless Session/Module state.
  rpe-cli       `rpe` binary — thin driver over the engine (test surface).
  rpe-gui       `rpe-gui` (egui/eframe) — Library grid + Develop pane, binds
                to the headless Session. Runs hardware-accelerated under WSLg.
```

## Status by requested feature

| Feature | Status | Notes |
|---|---|---|
| Load Sony ARW | ✅ Done | A1 II decodes: 50.2 MP RGGB, 16-bit, levels, WB, color matrices |
| Display data & metadata | ✅ Done | `rpe info` — camera/lens/exposure/sensor/levels/GPS |
| Apply edits (model) | ✅ Done | `DevelopSettings`: WB, exposure, contrast, tone, color, crop, orientation |
| Rendering pipeline | 🟡 Shell | Stages declared + real histogram; pixel math pending |
| Cataloguing | ✅ Done | Import dir → pointers + cached metadata + edits in SQLite; parallel; dedup by path & content hash |
| Rating / culling | ✅ Done | 0–5 stars, pick/reject flags, color labels, tags, notes |
| Grouping / sorting | ✅ Done | Group by date/rating/label/flag/make/model/lens/tag; sort by capture/import/rating/filename/iso/focal |
| Interface stages model | ✅ Done | `Session` + `Module` (Library/Develop), selection/active, headless |
| Programmatic E2E tests | ✅ Done | 11 tests incl. real-sample decode (gated on file presence) |
| GUI | ✅ v1 | egui Library grid + Develop pane (preview from embedded JPEG); cull + edit persist live |

## CLI commands

`import`, `list` (filters + sort), `info`, `groups <by>`, `stats`, `rate`,
`flag`, `label`, `tag add|rm`, `note`, `develop show|set|reset`, `render`.

## Additions beyond the original ask

- **Duplicate detection** on import (path + streaming SHA-256 content hash).
- **Offline/missing-file** tracking field on assets.
- **Histogram** computed from raw sensor data (real, GUI-independent).
- EXIF **orientation** modelled; GPS extraction; WB NaN sanitization.

## Known limitations / TODO

- [ ] **Real render pipeline**: black/white normalization → demosaic → WB →
      camera-native→working color space (use `color_matrix`) → tone/contrast →
      color → crop/geometry → output. Currently a shell.
- [ ] **Embedded preview extraction** for fast thumbnails before full render
      (Sony `arw.rs` overrides `full_image`; wire that up). Big early UX win.
- [ ] **Color management**: working space + camera profiles (correctness).
- [ ] Virtual copies / edit snapshots / history; undo-redo.
- [ ] Collections/albums (vs. folder-based import).
- [ ] XMP sidecar read/write for Lightroom interop.
- [ ] More formats: CR3, NEF, RAF, DNG, … (extend `SUPPORTED_EXTENSIONS`).
- [ ] Query in SQL for large catalogs (currently in-memory over loaded assets).
- [ ] Re-scan to flag missing/moved originals.
- [ ] GUI v2: live-rendered develop preview (needs real pipeline), multi-select
      culling, filmstrip, filter/sort/group controls, histogram panel, import
      via native file dialog. Tidy egui 0.34 deprecations (Panel::top/right,
      Button::image).

## How to run

```bash
cargo build
cargo test
TARGET=~/.cache/rpe-target/debug/rpe
$TARGET --catalog ~/scratch/my.rpedb import ./samples
$TARGET --catalog ~/scratch/my.rpedb list
$TARGET --catalog ~/scratch/my.rpedb info 1
$TARGET --catalog ~/scratch/my.rpedb render 1

# GUI (WSLg): pass the catalog path as the first argument
cargo run -p rpe-gui -- ~/scratch/my.rpedb
```
