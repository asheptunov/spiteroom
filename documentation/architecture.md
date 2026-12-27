# Architecture

## Guiding principle: the engine is decoupled from the view

Everything that *does* something to a photo — decode, edit, render, catalog — is
a plain library with no UI dependency. The UI (and the CLI) are thin "views"
that call into it. This is a hard constraint: it keeps the whole system testable
headlessly and lets us swap or add views (GUI today, maybe a web/worker view
later) without touching the core.

```
            ┌──────────────┐      ┌──────────────┐
   views →  │   rpe-gui     │      │   rpe-cli     │   ← reference view +
            │  (egui app)   │      │  (rpe binary) │     headless test surface
            └──────┬───────┘      └──────┬───────┘
                   │  state + actions     │
            ┌──────▼──────────────────────▼───────┐
  engine →  │            rpe-catalog               │  catalog, import, cull,
            │   (SQLite, Session/Module, query)    │  query — persistence
            └──────────────────┬───────────────────┘
            ┌──────────────────▼───────────────────┐
            │              rpe-core                 │  decode, metadata, edit
            │  raw · metadata · develop · render    │  model, render pipeline
            │  · color · preview                    │
            └───────────────────────────────────────┘
```

## Crates

- **`rpe-core`** — the engine. RAW decoding (`raw`), a view-agnostic
  `metadata` model, the non-destructive `develop` edit model, the `render`
  pipeline, `color` science, and embedded-JPEG `preview` extraction. Depends on
  `rawler` for decode, but **that dependency is sealed inside `raw.rs`/
  `preview.rs`** — everything above speaks our own domain types.
- **`rpe-icc`** — [headless ICC transforms](icc.md) for display, output and
  soft proofing of encoded RGB rows before final quantization. Independent
  of the renderer, operating system and catalog.
- **`rpe-catalog`** — persistence and library management on top of core: a
  SQLite catalog of assets (pointers to originals + cached metadata + develop
  settings + cull state), directory import, rating/flag/label/tag culling, and
  filter/sort/group queries. Owns the headless `Session`/`Module` state the UI
  mirrors.
- **`rpe-touchpad`** — two-finger gestures from a Windows precision touchpad,
  through Direct Manipulation. Windows locks a gesture to one axis before it
  sends wheel messages, so over a zoomed Develop photo the GUI reads the
  gesture here and passes it on as ordinary scroll and zoom events. Empty on
  other platforms.
- **`rpe-cli`** (`rpe`) — a thin command-line driver over core+catalog. It's
  both a usable tool and our **end-to-end test surface**: anything the GUI can
  do should be reachable here, so behaviour can be tested without a window.
- **`rpe-gui`** — the native [egui](https://github.com/emilk/egui) app: a
  Library grid (thumbnails + culling) and a Develop pane with a **live preview**
  (the active RAW is rendered through the engine on a background thread as
  sliders move), a **live histogram** (luma or overlaid R/G/B, computed over the
  rendered output so it tracks every edit), and adjustment sliders. It holds no
  image/domain logic — it renders engine state and forwards user actions.

## How a photo flows through the system

1. **Import** (`rpe-catalog`): walk a directory, probe each RAW for metadata
   (cheap, no pixel decode), hash it for dedup, and store an *asset* row —
   a pointer to the original plus cached metadata and default develop settings.
   Originals are never copied or modified (non-destructive).
2. **Browse / cull** (catalog + view): list/filter/sort/group assets; set star
   ratings, pick/reject flags, color labels, tags, notes. All persisted.
3. **Develop** (core `develop` + `render`): the user adjusts a serializable
   `DevelopSettings`; the render pipeline interprets it against the decoded
   sensor data to produce a viewable image. Edits are just data — re-rendering
   from the original is always possible.
4. **Display / export** (view): the `RenderedImage` (RGBA8) is uploaded as a
   texture for the preview, or written to a file (`rpe render --out`).

## The non-destructive edit model

A photo's edits are a small, versioned, JSON-serializable `DevelopSettings`
struct (white balance, exposure, tone, color, crop/geometry). It never touches
pixels; the render pipeline does, on demand. Because edits are pure data, they
round-trip through the catalog, diff cleanly, and are snapshotted in durable
per-version History; virtual copies and XMP sidecars can build on that model.

## Testing strategy (where the decoupling pays off)

- **Unit / integration** tests live in `rpe-core` and `rpe-catalog` and run with
  no UI — synthetic inputs for pixel math, in-memory SQLite for the catalog.
- **CLI E2E** drives the whole stack through `rpe`.
- **A GUI smoke test** exercises the app's state layer headlessly.
- Real-photo decode/render tests use a private sample RAW fetched in CI.

See [`../CONTRIBUTING.md`](../CONTRIBUTING.md) and `../docs/TESTING.md` for the
gates (coverage on engine crates, PR repro requirements).
