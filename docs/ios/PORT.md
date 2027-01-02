# iOS engine port

Track application capabilities and their evidence in the [iPad feature parity
inventory](parity.md).

## Cross-check from a Mac

Use full Xcode with the iOS device and simulator SDKs and the Xcode command-line
tools. The standalone Command Line Tools package lacks the iOS SDKs. If
`xcrun` selects a different installation, set `DEVELOPER_DIR` for the shell
running the check.

From a clean repository checkout, use rustup and the toolchain pinned in
`rust-toolchain.toml`:

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
xcrun --sdk iphoneos --show-sdk-path
xcrun --sdk iphonesimulator --show-sdk-path
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/ios/check.sh
```

The script runs these two compile checks:

```sh
cargo check --locked -p rpe-core -p rpe-catalog --target aarch64-apple-ios
cargo check --locked -p rpe-core -p rpe-catalog --target aarch64-apple-ios-sim
```

This is optional local tooling. The script reports `BLOCKED` and exits with
status 3 on Windows and other non-Mac hosts or when an SDK or Rust target is
missing. The check covers the engine libraries, including the bundled SQLite C
build. Device and simulator test execution and the GUI, CLI, updater and
ONNX Runtime-backed AI crate are outside this phase.

## Portability audit

| Area | Finding |
| --- | --- |
| File operations | The catalog shares the Darwin backend with macOS. Both platforms use `renamex_np` for atomic no-overwrite imports and renames. On iOS, CoreFoundation queries whether the volume is local and supports persistent file IDs; an unavailable or unsupported answer retains content-hash identity. |
| Home and temporary directories | `rpe_catalog::open_apps::folder` reads `HOME` or `USERPROFILE` for desktop app discovery. It assumes other desktop processes can see that folder. An iOS host should pass app-container paths explicitly and keep desktop app discovery out of the mobile flow. Engine test helpers use temporary directories. Catalog staging files are created beside their destinations. |
| Separators and long paths | Filesystem paths use `Path` and `PathBuf`. The forward slash in stored location keys and backup labels is normalization. Rename validation rejects Windows-reserved characters for portable names. Windows long-path prefix handling is compiled only on Windows. |
| Drives and external files | Offline-volume detection recognizes desktop mounts such as `/Volumes`, `/media` and Windows drive or UNC roots. iOS storage access and availability need to come from the app host, which owns the sandbox and any security-scoped document access. Catalog paths and filesystem identities need runtime verification against those locations. |
| Trash and durability | The catalog accepts a platform trash implementation. iOS needs its own host integration before using it for deletion. The Darwin backend syncs parent directories on a best-effort basis. File locking, trash behavior and external-provider semantics require device or simulator tests. |

## Test on Apple silicon and the iOS simulator

Fetch and verify the repository's fixture release first. The script also
reuses verified fixtures from other worktrees when available.

```sh
RPE_REQUIRE_SAMPLES=1 scripts/fetch-sample.sh
TMPDIR=/private/tmp RPE_REQUIRE_SAMPLES=1 cargo test --locked --no-fail-fast -p rpe-core -p rpe-catalog
RPE_REQUIRE_SAMPLES=1 cargo test --locked --release -p rpe-core --test parity_samples -- --ignored --nocapture
```

The catalog tests require a real temporary-directory path on macOS because
the catalog deliberately rejects symlinked library folders. The unchanged
Lightroom parity baseline passed all 65 cases on macOS arm64. The separate
`v2_reference` suite reported 7 of 228 pixel-exact mismatches on both this
branch and its desktop base. That result is independent of the Lightroom
baseline ratchet.

### Package and launch the simulator test apps

Use the same full Xcode and Rust simulator target as the compile check.
On an Apple-silicon Mac with a booted iOS or iPadOS simulator, run:

```sh
scripts/ios/simulator-app.sh catalog
scripts/ios/simulator-app.sh parity
```

Each command stages checksum-verified sample files inside the app along with
any checked-in catalog SQL fixtures it needs, then prints the path to a signed
`.app` in a temporary directory. The suites fail if a required sample is
missing. The parity app runs the existing ratchet against the committed
`parity_baseline.json` automatically.

1. In Device Hub, select the booted simulator and open the Info inspector.
   In **Apps**, choose **Add (+)**, select the generated `.app`, then choose
   **Open**.
2. Go to the simulator Home Screen and tap the installed test app. The app
   runs the suite and exits. No launch arguments are needed.
3. Find the newest `Documents/engine-tests.log` for that launch under
   `~/Library/Developer/CoreSimulator/Devices/<UDID>/data/Containers/Data/Application/`.
   The Rust `test result:` line reports the outcome. A log that stops before
   that line is an incomplete run. Reopening the same app replaces its log.

The catalog app runs `catalog_suite`, including the bundled SQLite WAL
cases. The source-wiring check, manual History timing probe, and tests that
require desktop APIs run on desktop. Catalog unit tests, `dcp_store`,
micro-detail, and the other core test binaries are outside this app runner.
The apps run locally on a simulator without physical-device signing or a
`simctl` session.

Both release apps passed on an 11-inch iPad Pro (M4) simulator running
iPadOS 27.3. The catalog app passed 276 tests in 5.17 seconds. The parity app
checked all 65 cases against the unchanged baseline in 3.83 seconds. Neither
run reported ignored or filtered tests.

## Native service boundary

The UIKit host and Rust app communicate through a small C ABI. Objective-C
uses UIKit and Foundation directly, and Rust owns the catalog, editing and
rendering. No additional binding generator or Objective-C runtime dependency
is required. The hand-written declarations are limited to the host and
`ios/bridge/src/native.rs`.

| Entry or handle | Thread and ownership |
| --- | --- |
| `spiteroom_main` | UIKit main thread. The optional C filesystem path is borrowed for the synchronous initial copy, and may be null. winit owns the event loop. |
| `spiteroom_attach_view` | UIKit main thread. The UIView pointer is borrowed from winit during the call. UIKit retains its window and recognizers, and the host tracks scene/window references weakly. |
| `spiteroom_scene_attached`, `spiteroom_scene_active`, `spiteroom_cancel_requests` | UIKit main thread. No transferred memory. Scene interruption, disconnection and memory warnings invalidate the Rust request generation and signal existing renderer cancellation flags. The active scene must have a window before new work can start. |
| `spiteroom_scope_acquire` | Rust worker only. Bookmark bytes and the NUL-terminated relative path are borrowed during the call and copied by Foundation. The cancellation callback and its request pointer are borrowed until the call returns. On success a single owned opaque lease is returned, or null with a typed error on failure. |
| `spiteroom_scope_path` | Worker only. The lease owns the returned C path. Rust copies it before returning the lease to catalog callers. |
| `spiteroom_scope_release` | Any worker. Consumes the acquired handle exactly once and releases the coordination accessor, which then stops security-scoped access. Rust `Drop` owns this obligation. |

Native bookmark grants are device-local. Managed library grants identify the
selected drive or library parent. The resolver checks that parent's
`.library-id` marker against the portable library token before resolving
originals. It rejects traversal, absolute path components and symlink indirection, and
checks the canonical original stays inside the managed `Originals` directory.
Enumeration ignores hidden files and folders, and combines duplicate locations
in a deterministic order across grants. File coordination
and security-scoped access stay open until the catalog releases its
`ResolvedFile`, including deferred reads that retain the lease. Bookmark
resolution failures report stale grant, permission, offline, missing,
cancelled or other failure. Rust maps these to the catalog availability
model. Stale grants require renewing the grant through the Files picker.

UIKit's memory-pressure and interruption callbacks do not join workers or run
file reads. Outstanding requests become cancelled before any later generation
can publish. The bundled preview worker forwards cooperative cancellation to
the renderer and checks its generation before presenting results. An already
running decode may finish at its next safe boundary. On returning to the
foreground the preview worker can resume with the current edit settings. This
phase supports one active scene. The #366 Files picker stores device-local bookmarks and SHA-256 photo identities in Application Support. Shared catalog integration remains open.

Run the independent desktop bridge suite with:

```sh
cargo test --locked --manifest-path ios/bridge/Cargo.toml
cargo clippy --locked --manifest-path ios/bridge/Cargo.toml --all-targets -- -D warnings
# Explicit desktop-only test of experimental managed catalog format 11.
cargo test --locked --manifest-path ios/bridge/Cargo.toml --features managed-catalog-test \
  --test catalog_roundtrip -- --ignored
```

It covers successful reads and lease release, stale and denied grants,
interruption during an outstanding read, invalidated completion and the
released schema writer guard. The explicit experimental test imports, queries,
edits and renders a generated DNG through the bridge resolver before reopening
on desktop and comparing pixels. The app host catalog tests cover a shared
released-format referenced catalog and exact pixel comparison. Additional resolver tests
cover path escape, missing originals, hidden imports, multi-grant deduplication
and cancellation during candidate acquisition.

A fixture-enabled Debug build on the iPad Pro 11-inch (M4), iPadOS 27.3
simulator, rendered the bundled RAW, switched to Settings, then returned to
the same app process. UIKit reported resignation, background, foreground and
activation, and the Rust worker generated a fresh preview after resuming.

## Full-size JPEG export (#370)

In Develop, choose Export, set JPEG quality (1–100, default 100), then
choose Continue. Return from Before to the edited photo before exporting. The worker captures the working edit recipe, including
saved raster mask coverage, and renders 512-pixel native windows at the
photo's full output size. It drops the preview working buffers before export,
retains one native camera guide, and spools RGB in bands to an anonymous
file in the app's temporary directory. The same JPEG encoder used on desktop
reads eight RGB rows at a time. The output is a named JPEG in its own
randomly named temporary directory. UIKit receives only its local file URL and
owns cleanup after the chosen activity completes or the share sheet is dismissed.
At startup the app removes abandoned render jobs in its dedicated temporary
export directory. Previously shared files get a 24-hour grace period for
an activity extension that may outlive an interrupted app process.
The program opens RAW sources read-only. Cancellation or background interruption
stops the render and removes unpublished output.

The v1 tiled path supports rendered local adjustments and native geometry,
including saved Subject and Background masks and Auto Mask brush strokes
(#1019). Auto Mask resolves each stroke's first-point color on the same
pre-local working grid as the desktop renderer, using padded sensor patches
and sharing the native guide. One float RGB sample is retained per distinct
reference pixel for each edit and sampling scale. Native detail, reduced
preview tiles, and native mask overlays use the same reference sampling.
Whole-photo AI denoise remains unsupported for iPad export and can be
exported on desktop. The JPEG contains the built-in sRGB ICC profile.
Original metadata is omitted; custom output profiles and resize presets are
future work.

Gallery selection also exports full-size JPEGs. Selected photos use their
saved catalog recipes and verified originals, with one in-flight decode and
render. The batch stages each finished JPEG in a private directory, using
case-insensitive unique filenames and exclusive publication. The progress
dialog reports completed photos and temporary storage; cancelling stops the
current render and the following photos. Completed photos and per-photo
failures appear together before saving. Files receives the completed JPEGs
through its native export-as-copy picker, and handles conflicts in the
destination. Completing the save or explicitly discarding the prepared
batch removes staging. Dismissing the picker returns to the prepared
results, allowing a different destination without rendering again.

On an isolated iPad Pro 11-inch (M4) simulator running iPadOS 27.3,
managed fixture originals from two different RAWs with the same stem
were recovered into the Gallery. Selecting both saved `duplicate.jpg` and
`duplicate-2.jpg` to On My iPad, both 8640 × 5760, with embedded
sRGB IEC61966-2.1. With one fixture temporarily missing, the result showed
one ready photo and named the missing original. Saving the successful photo
to the same destination presented Replace, Keep Both and Stop; Keep Both
preserved the initial SHA-256 digests and created `duplicate 2.jpg`. After
each handoff, the private export directory contained no staged jobs.
The original fixture was restored after the test. Cancelling an active
batch returned a cancellation report and skipped the remaining photos.
In the revised Files handoff, cancelling the destination picker twice
kept the same two prepared JPEGs and allowed retry without rendering.
An outside tap left the report open. Explicit Discard removed all staging.

Verification on macOS arm64 used the checksum-verified 49.77 MP
`DSC00121.ARW` (8640 × 5760) with Exposure +0.75 and Contrast −20.
The original optimized tiled output was byte-identical to the same full-resolution
desktop renderer and quality-100 JPEG before ICC embedding was added. The
updated host test compares against the profiled desktop encoder and inspects
the embedded ICC and absent EXIF independently. The tiled export took 7.41 seconds.
The process's kernel peak physical footprint was 446.5 MiB through the tiled
export, and 1814.6 MiB after the whole-frame desktop reference. These are
sequential peak readings from one process, including RAW decode. The synthetic
parity test also checks rotated/cropped multi-tile output, sharpening, saved
Subject and Background raster adjustments and output cleanup. Cancellation is
covered by the interaction suite.

For #1019, the checksum-verified 49.77 MP RAW was exported on macOS arm64
with a persisted Paint and Erase Auto Mask recipe. The full-size quality-100
JPEG, including its sRGB ICC profile, was byte-identical to desktop. The
optimized host export took 13.09 seconds and had a kernel peak physical
footprint of 464.8 MiB, including decode. The subsequent whole-frame desktop
comparison peaked at 2459.0 MiB. On a separate optimized host render-worker
run, a stale tile request was discarded after submitting an Auto Mask edit.
Both new detail tiles matched their whole-photo grids byte-for-byte. The
first reduced tile took 149.35 ms and the native tile 790.96 ms, with kernel
peak footprint 552.6 MiB before the desktop comparison. Physical iPad Auto
Mask detail and export acceptance remains outstanding.

On the iPad (A16) simulator with iPadOS 27.3, the fixture-enabled optimized
Debug build exported the same RAW at Exposure +0.93 EV and quality 100.
A cancelled run returned to Develop; a retry took 9.11 seconds with kernel
peak footprint 324.0 MiB, including preview and renderer. The system share
sheet showed a 28.3 MB JPEG. Saving to local Files copied the exact bytes
of the temporary JPEG; Save Image showed the add-only Photos permission
prompt and created an 8640 × 5760 photo. Photos added 192 container bytes
while the decoded pixels matched the Files JPEG exactly (per-channel MAE,
RMSE and maximum absolute difference were all zero). The temporary output
was removed after both activity completions. No external transfer was made.
A signed optimized Debug build at `373c8b08` was installed in place on an
11-inch iPad Pro (M4), iPadOS 27.2.1, and opened the existing DebugCatalog
with `DSC00121.ARW` and saved Subject Exposure +1.57 EV. The edit was
confirmed before export. At 8640 × 5760 and quality 100, an active export
was cancelled and retried; the complete retry took 8.46 seconds to reach
JPEG handoff. Kernel peak footprint was 594.9 MiB (cold preview 524.0 MiB,
first export start 548.7 MiB). The system share sheet presented a 26.3 MB
JPEG with AirDrop and Save Image available. Dismissing the sheet returned
to the same edited photo, Subject +1.57, in the same process. The device
survived both runs without jetsam. No personal Photos write, recipient
selection or external transfer was performed. Physical AirDrop recipient
verification remains outstanding.

Run the optional host parity check from the repository root with the
checksum-verified fixture staged in `samples/`:

```sh
cargo test --locked --release --manifest-path ios/rust/Cargo.toml --test interaction \
  render::export::tests::fifty_megapixel_export_matches_desktop -- --ignored --nocapture
```

For batch archive validation after integrating the release-readiness lane, build an
unsigned device archive and a separate generic iOS Simulator Debug app from
the same clean commit. Verify the archive privacy manifest includes disk-space
reason E174.1: the export worker reads available capacity exclusively to size
its on-device temporary output. Install only the simulator app in an isolated
fixture catalog and repeat selected RAW export, AI-denoised refusal, Files
retry and cleanup. Record the exact build revision.
