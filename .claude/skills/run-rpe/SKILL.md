---
name: run-rpe
description: Build, launch, and drive RawPhotoEditor — the rpe-gui desktop app and the rpe CLI. Use to run/start/screenshot the GUI, or to import/list/develop/render RAW files through the CLI to confirm a change works in the real app (not just tests). Windows.
---

# Run RawPhotoEditor

RawPhotoEditor is a Rust workspace: an **egui/eframe desktop GUI** (`rpe-gui`) and
a **CLI** (`rpe`) over the same headless engine (`rpe-core` decode/develop/render,
`rpe-catalog` SQLite catalog). Two drivable surfaces:

- **CLI** — a `curl`-style smoke path: import RAWs → list → set develop edits →
  render a real developed PNG. Fast, deterministic, no display. Use this first to
  confirm engine/catalog changes.
- **GUI** — the real native window. Driven headlessly for a screenshot by
  `gui-shot.ps1` (launches the built `rpe-gui.exe`, waits for it to paint, and
  `PrintWindow`-captures the window to a PNG). Use this to confirm a GUI change
  renders.

Paths below are relative to the repo root. This skill is **Windows-only** (the
GUI screenshot driver uses Win32 GDI); the CLI path works on any platform.

## Prerequisites

- Rust toolchain (`cargo`, pinned by `rust-toolchain.toml`; verified `cargo 1.96`).
- Windows + PowerShell for the GUI screenshot driver. `sccache` is wired as
  `rustc-wrapper` in `.cargo/config.toml` — already installed here.
- Real sample RAWs live in `samples/` (ARW, CR2, CR3, NEF, RAF, DNG). No fixture
  download needed for either driver.

## Build

Debug is fine for dev (GUI is snappy; CLI `render` is slower in debug but works):

```bash
cargo build -p rpe-gui -p rpe-cli
```

Binaries land at `target/debug/rpe-gui.exe` and `target/debug/rpe.exe`.
**Note the CLI binary is `rpe.exe`, not `rpe-cli.exe`** (the crate is `rpe-cli`,
the `[[bin]]` is `rpe`).

## Run: CLI (`rpe`) — agent path

The CLI takes a global `--catalog <path>` before the subcommand. Build a throwaway
catalog from the sample RAWs and drive the full engine:

```bash
BIN=target/debug
CAT="$TMP/run-demo.rpedb"        # any scratch path; created on first use
rm -f "$CAT"

# Import the sample RAWs (top level only; roll CR3 unpacks to 3 frames → 11 assets)
"$BIN/rpe.exe" --catalog "$CAT" import samples --no-recursive

"$BIN/rpe.exe" --catalog "$CAT" list                     # tabular asset list
"$BIN/rpe.exe" --catalog "$CAT" stats                    # summary counts
"$BIN/rpe.exe" --catalog "$CAT" groups model             # group counts by camera

# Cull metadata
"$BIN/rpe.exe" --catalog "$CAT" rate 1 5
"$BIN/rpe.exe" --catalog "$CAT" list --min-rating 5      # filters: --flag --label --tag --model --edited …

# Set a develop edit and render the full pipeline to a PNG (real developed image)
"$BIN/rpe.exe" --catalog "$CAT" develop set 1 --exposure 0.5 --contrast 20
"$BIN/rpe.exe" --catalog "$CAT" render 1 --out "$TMP/render.png" --max-dim 800
```

`render` prints the full pipeline plan (Decode → Demosaic → WhiteBalance →
ToneAndContrast → Sharpen → …) plus a histogram, and writes the developed image.
Open `$TMP/render.png` to confirm — asset 1 (`DSC00121.ARW`) is the dove-on-branch
sample. `rpe <cmd> --help` lists every flag; `rpe --help` lists all subcommands.

## Run: GUI (`rpe-gui`) — agent path (screenshot)

`gui-shot.ps1` launches the real `rpe-gui.exe` against a catalog, waits for it to
paint, screenshots the window, and closes it. From the repo root:

```bash
# Isolate config/data so the app opens fresh (env vars are read by app_paths.rs).
ISO="$TMP/gui-iso"; rm -rf "$ISO"; mkdir -p "$ISO/appdata" "$ISO/localappdata"
APPDATA="$(cygpath -w "$ISO/appdata")" LOCALAPPDATA="$(cygpath -w "$ISO/localappdata")" \
  powershell.exe -ExecutionPolicy Bypass -File .claude/skills/run-rpe/gui-shot.ps1 \
  -Bin target/debug/rpe-gui.exe -Catalog "$CAT" -Out "$TMP/gui.png" -WaitMs 6000
```

Then **look at `$TMP/gui.png`** (Read tool). A fresh catalog opens on the **Library**
grid: module tabs (File / Library / Develop), left sidebar (All Photos, Imports,
Folders), the Filter/Sort/Group-by bar, and thumbnails of all 11 samples.

- `-Catalog` is the GUI's first positional arg (the catalog to open). Reuse the CLI
  demo catalog for a populated grid.
- `-WaitMs` (default 4000) is the paint delay after the window appears — raise it
  (6000) so background-thread thumbnail/preview decode lands before the shot.
- The `APPDATA`/`LOCALAPPDATA` override is **why the shot is reproducible**: the app
  persists window/session state under those dirs, so a stale run otherwise reopens
  mid-zoom in Develop. A fresh isolated dir + fresh catalog → clean Library grid.
- Exit codes: `2` binary missing, `3` window never appeared, `4` capture failed.

## Run: GUI — human path

```bash
target/debug/rpe-gui.exe                 # opens the default per-user catalog
target/debug/rpe-gui.exe path/to.rpedb   # opens a specific catalog
```

A window opens; close it to quit. Useless for an agent (blocks, no programmatic
handle) — use `gui-shot.ps1` instead.

## Test

The GUI's interaction tests use `egui_kittest` (drives real pointer/keyboard input
through the actual widgets) — the sanity-check layer, not the main event:

```bash
cargo test -p rpe-gui         # 254 tests incl. kittest smoke + slider interaction
cargo test -p rpe-cli
```

For commit-worthy checkpoints and PRs, use the repo's CI ladder
(`scripts/ci-local.sh …`) documented in `AGENTS.md` — that is the merge gate, not
this skill.

## Gotchas

- **CLI binary is `rpe.exe`.** The crate is `rpe-cli` but its `[[bin]]` name is
  `rpe`. `target/debug/rpe-cli.exe` does not exist.
- **`--catalog` is global and goes *before* the subcommand:**
  `rpe --catalog X list`, not `rpe list --catalog X` (the latter also parses, but
  keep the global form). Default catalog is `catalog.rpedb` in the cwd.
- **The GUI persists session state per-catalog and window state per-user-dir.** The
  active module (Library/Develop), selected asset, and zoom are stored in the
  *catalog*; window geometry under `APPDATA`/`LOCALAPPDATA`. Without the isolated
  env + fresh catalog, `gui-shot.ps1` reopens wherever you last left it (often a
  full-bleed zoomed Develop preview) — looks like the driver "grabbed the wrong
  thing" but it's just restored state.
- **Screenshot uses `PrintWindow` with `PW_RENDERFULLCONTENT` (flags=2), not
  `CopyFromScreen`.** The eframe canvas is GPU-composited (glow/OpenGL). Plain
  `BitBlt`/`CopyFromScreen` captured whatever window was *on top* at the target's
  coordinates (e.g. the terminal), and without the full-content flag `PrintWindow`
  returns a black client area for the GL surface. Don't "simplify" it back.
- **`render` is CPU-heavy at full res.** Pass `--max-dim 800` for a quick check;
  drop it only when you need the full-resolution output. Debug builds are slower
  still but correct.
- **Roll files unpack.** `canon_r6ii_roll.CR3` is a 3-frame burst → 3 assets
  (`…#1`, `…#2`), so `samples/` (10 files) imports as 11 assets.

## Troubleshooting

- `rpe-cli.exe: No such file or directory` → use `rpe.exe` (see Gotchas).
- `gui-shot.ps1` exits `3` (window never appeared) → the build is stale or the app
  crashed on launch; run `target/debug/rpe-gui.exe <catalog>` directly and read the
  error. Logs also go under `<LOCALAPPDATA>/RawPhotoEditor/logs`.
- Screenshot is all black / shows the wrong window → you edited the driver back to
  `CopyFromScreen` or dropped the `flags=2` full-content flag. Restore `PrintWindow`.
- `unexpected argument '--min-stars'` (or similar) → check `rpe <cmd> --help`; the
  rating filter is `--min-rating`, and flag/label values are enums the help lists.
