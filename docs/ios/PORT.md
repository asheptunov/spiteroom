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
| File operations | The catalog shares the Darwin backend with macOS. The iOS SDK declares `renamex_np` and uses the same 64-bit `statfs` layout. This preserves the atomic no-overwrite operation used by imports and renames. |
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
