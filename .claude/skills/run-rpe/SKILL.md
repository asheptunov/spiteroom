---
name: run-rpe
description: Build, launch, and drive RawPhotoEditor — the rpe-gui desktop app and the rpe CLI. Use to run/start/screenshot the GUI, or to import/list/develop/render RAW files through the CLI to confirm a change works in the real app (not just tests). Windows and macOS.
---

# Run RawPhotoEditor

RawPhotoEditor is a Rust workspace: an **egui/eframe desktop GUI** (`rpe-gui`) and
a **CLI** (`rpe`) over the same headless engine (`rpe-core` decode/develop/render,
`rpe-catalog` SQLite catalog). Two drivable surfaces:

- **CLI** — a `curl`-style smoke path: import RAWs → list → set develop edits →
  render a real developed PNG. Fast, deterministic, no display. Use this first to
  confirm engine/catalog changes.
- **GUI** — the real native window. Driven headlessly for a screenshot: on
  **Windows** by `gui-shot.ps1` (`PrintWindow`), on **macOS** by `gui-shot.sh`
  (ScreenCaptureKit). Both launch the built binary, wait for it to paint,
  capture its window to a PNG, and close it. Use this to confirm a GUI change
  renders.

Paths below are relative to the repo root. The **CLI path is cross-platform**.
The **GUI screenshot driver has a Windows variant (`gui-shot.ps1`, Win32 GDI)
and a macOS variant (`gui-shot.sh`, ScreenCaptureKit)** — use the one for your
OS. Commands are shown per platform where they differ (mainly the `.exe`
suffix, the isolation env var, and the screenshot driver).

## Prerequisites

- Rust toolchain (`cargo`, pinned by `rust-toolchain.toml`; verified `cargo 1.96`).
- Windows + PowerShell for the GUI screenshot driver. `sccache` is wired as
  `rustc-wrapper` in `.cargo/config.toml` — already installed here.
- macOS: `swift` (Xcode command-line tools) for the GUI screenshot driver, and
  **Screen Recording permission** granted to your terminal/host app (System
  Settings → Privacy & Security → Screen Recording, then relaunch the app) —
  ScreenCaptureKit needs it (see Troubleshooting). The CLI path needs neither.
- Real sample RAWs live in `samples/` (ARW, CR2, CR3, NEF, RAF, DNG). No fixture
  download needed for either driver.

## Build

Debug is fine for dev (GUI is snappy; CLI `render` is slower in debug but works):

```bash
cargo build -p rpe-gui -p rpe-cli
```

Binaries land at `target/debug/rpe-gui.exe` and `target/debug/rpe.exe` on
Windows, or `target/debug/rpe-gui` and `target/debug/rpe` on macOS (no `.exe`).
**Note the CLI binary is `rpe`(`.exe`), not `rpe-cli`** (the crate is `rpe-cli`,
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

On **macOS** the commands are identical without the `.exe` — e.g.
`./target/debug/rpe --catalog "$CAT" import samples --no-recursive`, then
`… render 1 --out "$TMP/render.png" --max-dim 800` and `open "$TMP/render.png"`
(verified: it renders the dove-on-branch photo).

## Run: GUI (`rpe-gui`) — agent path (screenshot)

Use the driver for your OS: **Windows → `gui-shot.ps1`**, **macOS →
`gui-shot.sh`**. Both take the same idea — launch the binary against a catalog,
wait, capture the window to a PNG, close — then you **look at the PNG**.

### Windows (`gui-shot.ps1`)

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

### macOS (`gui-shot.sh`)

`gui-shot.sh` launches the real `rpe-gui` against a catalog, waits for its window
to appear and paint, captures it with **ScreenCaptureKit**, and closes it. From
the repo root:

```bash
# Isolate config/data so the app opens fresh. On macOS the app reads $HOME
# (app_paths.rs → $HOME/Library/Application Support/RawPhotoEditor), so a fresh
# HOME is the whole isolation knob. Override it only on the LAUNCH, not the build.
ISO="$TMP/gui-home"; rm -rf "$ISO"; mkdir -p "$ISO"
HOME="$ISO" ./.claude/skills/run-rpe/gui-shot.sh \
  --bin target/debug/rpe-gui --catalog "$CAT" --out "$TMP/gui.png" --wait-ms 6000
```

Then **look at `$TMP/gui.png`** (Read tool). A fresh catalog opens on the
**Library** grid: module tabs (File / Library / Develop), left sidebar (All
Photos, Imports, Folders), the Filter/Sort/Group-by bar, and thumbnails of every
sample (verified: the shot shows exactly this). The PNG is at native Retina
resolution (≈2× the logical window, e.g. 2560×1696 for a 1280×848 window) —
that's expected; don't force a downscale.

- `--catalog` is the GUI's first positional arg (the catalog to open) — same as
  every platform. Reuse the CLI demo catalog for a populated grid.
- `--wait-ms` (default 4000) is the paint delay after the window appears — raise
  it (6000) so background-thread thumbnail/preview decode lands before the shot.
- The fresh `HOME` is **why the shot is reproducible**: the app persists window
  and per-catalog session state under Application Support, so a stale run
  otherwise reopens mid-zoom in Develop. Fresh HOME + fresh catalog → clean grid.
- Capture is by **process id → window id**: `windowid.swift` finds the largest
  on-screen window owned by the launched PID (works without any permission), and
  `capture.swift` grabs that window's composited buffer via
  `SCScreenshotManager`. Like the Windows `PrintWindow` path, it captures the
  GPU/`glow` canvas correctly and is independent of occlusion/z-order.
- Exit codes: `2` binary missing, `3` window never appeared, `4` capture failed
  (a `4` with a Screen Recording message = the permission gate; see
  Troubleshooting).

## Run: GUI — human path

```bash
# Windows
target/debug/rpe-gui.exe                 # opens the default per-user catalog
target/debug/rpe-gui.exe path/to.rpedb   # opens a specific catalog

# macOS (no .exe)
./target/debug/rpe-gui                    # opens the default per-user catalog
./target/debug/rpe-gui path/to.rpedb      # opens a specific catalog
```

A window opens; close it to quit. Useless for an agent (blocks, no programmatic
handle) — use `gui-shot.ps1` / `gui-shot.sh` instead.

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

macOS-specific:

- **No `.exe`.** Binaries are `target/debug/rpe-gui` and `target/debug/rpe`.
- **Isolation is `HOME`, not `APPDATA`/`LOCALAPPDATA`.** On macOS both data and
  config resolve from `$HOME` (`app_paths.rs`: `$HOME/Library/Application
  Support/RawPhotoEditor`), so one `HOME=<tmp>` override on the *launch* line
  isolates the app. Don't override `HOME` for `cargo build` — it also relocates
  cargo/rustup and triggers a re-download.
- **Screenshot uses ScreenCaptureKit, not `screencapture -l`.** On macOS 15
  (Sequoia) the legacy single-window capture (`CGWindowListCreateImage`, which
  `screencapture -l` uses) was obsoleted and returns "could not create image
  from window". `capture.swift` uses `SCScreenshotManager` instead — it reads
  the window-server buffer, so the `glow`/GPU canvas captures correctly and
  occlusion doesn't matter. Do **not** "fix" it to `screencapture -R<rect>`
  (region by screen coords) — that grabs whatever overlaps those coordinates.
- **The window id is resolved by PID, not app name** (`windowid.swift` picks the
  largest on-screen window owned by the launched process), so a second instance
  never confuses it.

## Troubleshooting

- `rpe-cli.exe: No such file or directory` → use `rpe.exe` (see Gotchas).
- `gui-shot.ps1` exits `3` (window never appeared) → the build is stale or the app
  crashed on launch; run `target/debug/rpe-gui.exe <catalog>` directly and read the
  error. Logs also go under `<LOCALAPPDATA>/RawPhotoEditor/logs`.
- Screenshot is all black / shows the wrong window → you edited the driver back to
  `CopyFromScreen` or dropped the `flags=2` full-content flag. Restore `PrintWindow`.
- `unexpected argument '--min-stars'` (or similar) → check `rpe <cmd> --help`; the
  rating filter is `--min-rating`, and flag/label values are enums the help lists.

macOS:

- **`gui-shot.sh` exits `4` with a "Screen Recording permission" message** →
  ScreenCaptureKit is TCC-blocked. Grant Screen Recording to your terminal/host
  app (System Settings → Privacy & Security → Screen Recording), then **fully
  quit and relaunch that app** and retry — the grant only takes effect for a
  freshly launched process. This is the single most likely first-run failure.
  (A raw `swift capture.swift <pid> <out>` will print the same message.)
- **`gui-shot.sh` exits `3` (window never appeared)** → the build is stale or the
  app crashed on launch; run `./target/debug/rpe-gui <catalog>` directly and read
  the error. Logs go under `$HOME/Library/Logs` and the app's Application Support
  dir.
- **`rpe-cli: No such file or directory`** → use `rpe` (the `[[bin]]` name), no
  `.exe`.
- **`swift: command not found`** → install the Xcode command-line tools
  (`xcode-select --install`); `swift` runs the two capture helpers.
