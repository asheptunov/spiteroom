# Building Spiteroom for iPad

The permanent iPad app uses UIKit for scene integration and egui over Metal
for the interface. Its Rust runtime and preview engine are shared with the
[interactive spike](../../ios/spike/README.md). The production app has a
separate bundle identifier and app container. The current scaffold shows the
Rust engine readiness status and rendering process version when started
without a photo.

## Requirements

- Apple-silicon Mac with full Xcode 27.3 (or compatible Xcode and iPadOS SDK).
  Install the iOS simulator runtime in Xcode Settings, under Components.
  The target deploys to iPadOS 17.0 or later.
- rustup and the repository's pinned Rust toolchain. From a clean checkout:

  ```sh
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
  rustup target add aarch64-apple-ios aarch64-apple-ios-sim
  ```

- For a physical iPad, an Apple ID added in Xcode Settings → Accounts,
  an Apple Development certificate and a personal or development team.

There is no Windows-hosted build, simulator or device-signing path. Use
full Xcode on macOS. The standalone macOS Command Line Tools do not supply
these SDKs.

## Build and run in the simulator

Open `ios/app/Spiteroom.xcodeproj` in Xcode. Select the `Spiteroom` scheme
and an arm64 iPad simulator, then choose Product → Run (⌘R). This requires
no personal team or RAW fixture.

For a terminal build and launch from the repository root, first boot the
chosen iPad simulator in Xcode's Device Hub or the Simulator app:

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
xcrun simctl list devices booted
# Replace the value with the booted iPad's identifier.
sim=YOUR_SIMULATOR_UDID
xcodebuild -project ios/app/Spiteroom.xcodeproj -scheme Spiteroom \
  -configuration Debug -destination "id=$sim" \
  -derivedDataPath /tmp/spiteroom-ipad CODE_SIGNING_ALLOWED=NO build
xcrun simctl install "$sim" /tmp/spiteroom-ipad/Build/Products/Debug-iphonesimulator/Spiteroom.app
xcrun simctl launch "$sim" dev.spiteroom.ios
```

Expect the Photos screen with Open folder and Open photos controls. The
Xcode debug console should report the Metal adapter, the requested shader
limits and an attached UIKit window. An error during startup is logged
before the Rust entry point returns.

## Sign and run on a physical iPad

1. In Xcode Settings → Accounts, add the Apple ID. Select the team and open
   Manage Certificates. Create an Apple Development certificate if needed.
2. Connect an unlocked iPad to the Mac; trust the Mac on the iPad when
   prompted. Enable Developer Mode in Settings → Privacy & Security and
   follow the device's restart/confirmation prompts.
3. Create an ignored `ios/app/Local/Signing.xcconfig` with your team ID.
   The production app defaults to `dev.spiteroom.ios`. Keep this default
   if your development team can provision it. If the ID is unavailable,
   choose a unique development identifier and add the override shown below.
   Use an ID distinct from `dev.spiteroom.ios.spike`, including any local
   identifier configured for that spike.

   ```xcconfig
   DEVELOPMENT_TEAM = YOUR_TEAM_ID
   PRODUCT_BUNDLE_IDENTIFIER = dev.example.spiteroom
   ```

   The Xcode target uses automatic signing. `DEVELOPMENT_TEAM` can be found
   in the target's Signing & Capabilities tab after selecting the team.
   Xcode creates or updates the development provisioning profile for the
   identifier and connected iPad. Only `DEVELOPMENT_TEAM` is required in
   this file if the default production bundle identifier is available.
   If you change the identifier, use it in the `simctl launch` and
   `simctl terminate` commands below.
4. Open `ios/app/Spiteroom.xcodeproj`, select the `Spiteroom` scheme and
   the connected iPad as the run destination, then choose Product → Run.
   Resolve any Signing & Capabilities errors before retrying. If iPadOS
   requests trust for the development certificate, complete the prompt in
   Settings → General → VPN & Device Management.

For an unsigned arm64 device build, which verifies linkage independently of
provisioning:

```sh
xcodebuild -project ios/app/Spiteroom.xcodeproj -scheme Spiteroom \
  -configuration Release -destination 'generic/platform=iOS' \
  -derivedDataPath /tmp/spiteroom-ipad CODE_SIGNING_ALLOWED=NO build
```

## Optional photo preview in Debug

For a developer preview of Exposure, Contrast, Fit, 1:1 and pan/zoom, stage
the private repository fixture on a machine authorized to access it:

```sh
scripts/fetch-sample.sh
mkdir -p ios/app/Local
cp samples/DSC00121.ARW ios/app/Local/
```

Create `ios/app/Local/Debug.xcconfig` containing:

```xcconfig
SPITEROOM_DEBUG_FIXTURE = YES
```

Alternatively, pass `SPITEROOM_DEBUG_FIXTURE=YES` to the Debug
`xcodebuild` command. Run the app again and wait for the photo. The build
validates the fixture checksum against `scripts/fixture-checksums.sha256`.
A missing or invalid requested fixture produces a build error. The opt-in
flag has no effect on Release packaging. The Debug resource build phase
removes a previously staged fixture when the option is disabled. The app
opens the bundled photo only when built with the Debug option enabled.
Simulator installs can retain resources from earlier builds. For a completely
fresh simulator app container, uninstall and reinstall this app after backing
up any app data you want to keep. Keep the `Local` directory out of commits
and distribution.

For the simulator bench, launch with the standard spike argument:

```sh
xcrun simctl terminate "$sim" dev.spiteroom.ios
xcrun simctl launch "$sim" dev.spiteroom.ios --bench-interactive
```

Check the simulator system log or Xcode console for `interactive benchmark`.
The sequence adjusts Exposure, settles the render, zooms to 40%, pans,
zooms to 1:1 and returns to neutral Fit. Keep screenshots and device logs
containing the private photo in local storage.

## Build layout and diagnostics

The Xcode target invokes `scripts/ios/build-app-rust.sh` for every build.
Cargo selects `aarch64-apple-ios` for the device and
`aarch64-apple-ios-sim` for the simulator. Both Debug and Release use the
optimized Rust renderer. The shell honors Cargo's existing target directory
configuration and compiler wrapper, including per-worktree caches and
sccache when configured. Xcode's derived files directory holds a copy of the
correct archive for each SDK/configuration. No staged archive is required.

The shell is allowed to access repository source and Cargo caches through
Xcode's user-script sandbox setting. The production app uses a single scene.
UIKit attaches the winit window when both are available. The logs record
scene connection, activation, background and disconnect transitions, along
with adapter-dependent Metal limits and render timings.

The development app includes the Rust preview engine. `rpe-update` is excluded
from the iPad graph. Distribution and updates will use TestFlight or the
App Store, which requires App Store-managed application updates. Distribution
readiness and internal TestFlight steps are in [RELEASE.md](RELEASE.md).

## Verify Files access

On an iPad simulator, download a test RAW through Safari into Files Downloads.
Open the app, choose Open folder, select Downloads, and open a photo. Repeat
with Open photos and select the same file. The library contains one photo.
Terminate and relaunch, select the saved photo and verify its dimensions and
preview. Rename the test original in Files, relaunch and open the original.
Select the renamed file through Open photos and verify one library entry.

The app creates a shared SQLite catalog (`Library.rpedb`) in Application
Support. New libraries use format 9 and V2.1, the released desktop baseline.
Existing libraries keep their catalog format and saved rendering process.
`FilesLibrary.json` stores device-local access grants separately, including
older successful bindings as fallbacks. The catalog owns photo identity,
metadata, culling and Develop History. The first launch of an earlier build's
registry imports accessible originals into the catalog. Unavailable legacy
entries offer a reconnect action and can be retried by selecting the source.
Each new binding is checked against the original's recorded hash before use.
If different bytes appear at an existing referenced path, import stops with
instructions to choose a different name or folder. Explicit relinking of all
frames at that path is future work.

The iPadOS 27.3 simulator (11-inch iPad Air M4) imported a 54.2 MB Sony ARW
(8640 × 5760 pixels) from an On My iPad folder selected through the Files
picker. After choosing 3 stars, Pick, Green, Exposure +1.25 and Contrast
−45, terminating the app during Develop and reopening preserved the photo,
culling and edits. Undo restored Contrast 0 and retained Exposure +1.25.
Terminating a second time preserved the undo cursor and Redo restored
Contrast −45. Read-only SQLite inspection confirmed format 9 and V2.1, with
separate Import, Exposure, Contrast, Undo and Redo history entries. The
installed desktop 0.6.1 MCP reader opened a copy of the actual simulator
catalog and returned the same Exposure, Contrast, rating, Pick flag and
photo identity. Host
integration tests verify source rename/rebind, fallback grants, stale and
changed originals, legacy migration, and the same catalog raster mask
rendered by the desktop engine. A separate test accepts a Subject result
through the Masking application state, commits its local adjustment, reopens
the catalog and tests Undo and Redo. The integrated simulator Masking view
loaded the saved recipe, but native Vision reported a selection failure on that simulator. Physical
11-inch iPad Pro M4 (iPadOS 27.2.1) verification used the signed Debug build
and an isolated fixture catalog. Native Subject selection covered the bird;
a +1.57 EV local adjustment rendered the brighter bird. Cold relaunch and
reopening Masking restored Subject and +1.57 EV. Two Undo actions restored
local exposure to zero and removed Subject; two Redo actions restored the
same raster and edit. The saved database reported format 9, V2.1 and one
Subject raster anchored to frame zero. The installed desktop 0.6.1 reader
reopened a copy with the verified matching RAW and read Subject and +1.57
EV. During physical relaunch the 2160 × 1440 preview rendered in 4079 ms
(4085 ms through texture enqueue), with a sampled process peak of 558.8 MiB
and settled undo/redo frames at 86–151 ms through texture. Physical external
drives and iCloud eviction remain outstanding. Card ingest evidence is
recorded below.

### Isolated physical fixture catalog

For this opt-in Debug workflow, stage the private RAW as described above.
Create an ignored `ios/app/Local/DebugFixtureInfo.plist` from the standard
app Info.plist and add `UIFileSharingEnabled` and
`LSSupportsOpeningDocumentsInPlace` Boolean keys, both true. Build Debug
with `SPITEROOM_DEBUG_FIXTURE=YES` and
`INFOPLIST_FILE=Local/DebugFixtureInfo.plist` and the existing development
signing configuration. Launch the installed development app using
`xcrun devicectl device process launch --device DEVICE_ID --terminate-existing
 dev.spiteroom.ios -- --catalog-fixture` (one command). Open the folder
On My iPad → Spiteroom → Spiteroom Debug Fixture through the system picker.
The Debug launch argument uses a distinct `DebugCatalog` directory in
Application Support. Subsequent launches with the same argument reopen that
catalog, including after app upgrades that preserve the app container. The
fixture staging never overwrites an existing copy. Release builds have no
fixture setup or alternate test catalog launch mode.

### Copy to library (#366)

Use a test folder containing several RAW files and select Copy to library →
Copy folder. The Photos view shows the current file, total file count and
Cancel. Select the same files through Copy photos and confirm the library
contains a single entry per original. For an interruption check, cancel during
a larger batch; reopen the same source to finish the remaining copies. Move the
test source outside Files, terminate and relaunch the app, and open a copied
photo in Develop. The copy must render without the original source.

Managed originals are kept in Application Support/Originals, grouped by their
verified SHA-256 content identity and stored under their camera filenames.
Each copy is flushed, read back and published exclusively before its
directory entry is synced and registered. A durable pending marker supports
recovery until all probed frames have been added to the catalog. Recovery
adds missing frames without restoring previously hidden photos. Verified
copies are recovered on the next launch even if the app terminated before
their registry or catalog entries could be saved. Partial
copies are never catalogued. Selecting these same bytes from a card or drive
reuses the verified local binding. Source files are opened for reading only.

In an isolated iPadOS 27.3 A16 simulator, the Files folder and multi-file
pickers copied three synthetic DNGs and deduplicated a second selection of two.
After removing the test source, relaunching rendered the first DNG at
512 × 512. A 30-file batch (67.1 MB each) showed per-file progress, Cancel
preserved seven completed catalog entries and one verified pending entry.
Retry importing recovered the pending photo, and reselecting the folder
finished the batch. All 33 resulting original files matched their source
SHA-256 hashes, the catalog passed SQLite integrity checking, and no partial
files or duplicate original files remained. A separate synthetic original
staged in the published-file location without any registry row or source grant
was automatically recovered into the registry and catalog on relaunch.
On the physical iPad Pro M4, the product owner directly verified Copy to
library → Copy photos from a connected camera card, disconnected the card
and successfully opened the copied photo at 1:1 in the combined local
development build. Physical disk-full behavior and selectable dated or
external copy destinations remain outstanding.
A hash-verified three-frame Canon CR3 fixture also confirmed that recovering
a pending import after one frame was catalogued adds the other two frames
and preserves the first frame’s hidden state and rating. The desktop roll
import and extraction suite passed against the same fixture.

## Develop recipe parity

The simulator packages a verified RAW fixture and the tablet's shared
Develop-setting operations. It writes its settled preview and serialized
recipe in the test app's `Documents` directory. Replay both on the Mac:

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
app=$(scripts/ios/simulator-app.sh develop)
xcrun simctl install booted "$app"
xcrun simctl launch booted com.spiteroom.simulator-tests.develop
result=$(xcrun simctl get_app_container booted com.spiteroom.simulator-tests.develop data)/Documents
# After engine-tests.log reports success:
RPE_IOS_PARITY_RESULT="$result" cargo test -p rpe-core --release \
  --test develop_recipe_parity -- --ignored --nocapture
```

The replay uses the parity suite's 0.1 tolerance for mean ΔE, luma RMS and
chroma RMS. A replay from the iPadOS 27.3 simulator to macOS yielded
0.0 for all three metrics (512 × 341 comparison pixels). The image and
recipe are local test artifacts.

### Develop application checks (#368)

On the iPadOS 27.3 simulator (11-inch M4), the Debug build opened the
54.2 MB `DSC00121.ARW` from Files. An exposure scrub reached +0.95 EV, a
Fine increment reached +0.96 EV, and reopening from Photos retained that
edit and its previous undo step. Undo restored +0.95 EV. Other simulator
checks exercised exact numeric Tint entry, camera As shot mode, Custom
white balance, undo/redo, and Before comparison. The host worker suite
verified a serialized multi-control recipe and byte-identical native and
reduced tile references.

On an 11-inch M4 running iPadOS 27.2.1, a signed Debug build at `415250c6`
launched the opt-in 50 MP fixture at fit scale with the Light and Color
controls and Photos navigation. Physical Pencil, Magic Keyboard, sustained
scrub and 10-minute editing checks remain open, along with clipping
diagnostics, wipe/split comparison and other desktop
Develop controls tracked in the parity inventory.

## Verify the Gallery grid

On the iPadOS 27.3 simulator (11-inch iPad Pro M4), four RAW originals
from the Files registry migrated to six catalog assets, including three
frames of a Canon CR3 roll. The thumbnails appeared in the default catalog
order. Select mode applied four stars and a Pick flag to two distinct
photos. After Done and a cold relaunch, both photos retained their culling
values and the other four were unchanged. A thumbnail opened Develop and
Back returned to the Photos grid in the preceding simulator build.

Host tests cover visible-range work for 500 assets, focused-cell Space
activation, selection toggles, cancellation on viewport changes, bounded
cache entries and an actual roll thumbnail with a saved exposure adjustment.
The cache holds at most 64 textures, each at most 384 pixels per side, and
one decode at a time. The tests exercise the iPad grid and renderer but do
not measure physical-device scroll frame rate. Hardware Magic Keyboard,
trackpad scrolling, large-catalog Instruments verification and persistent
thumbnail storage remain separate parity checks.

### Gallery search, filters and sorting

The Gallery can combine rating comparisons, flag, label, tag, camera make,
camera model, file type and capture date, with filename search and six sort
fields in either direction. It displays the filtered count and total count.
The shared catalog projects the visible rows without loading Develop recipes
for these criteria. The Gallery refreshes the result when criteria or catalog
state change and retains its browse settings across navigation to Develop.

Host tests cover all six sort keys and both directions with pagination,
combined catalog predicates, exclusion of hidden photos, filename and extension
matching after source rebind (including roll frame names), cached search, date and rating composition, filter reset, keyboard text entry and
focus, and idle control rendering at widths of 320, 768 and 1194 points. The
app launched on the iPadOS 27.3 A16 simulator in an isolated debug container.
The Gallery header rendered with search, filters, sort and count controls.
Interactive simulator input was unavailable while the Mac was locked. Verify
combined filters and empty results with a populated catalog, opening Develop
from a filtered result, return scroll position and the keyboard and touch
controls on iPad. Grouping and folder, import and collection scopes are tracked
separately and remain open.

## Verify Develop gestures and keyboard input (#369)

Use a catalog with at least three RAW photos, ideally including a multi-frame
file. Open the middle photo from the gallery.

1. At Fit, swipe left and right on the picture. Each horizontal swipe steps
   one photo in gallery order on release. A vertical drag or small movement
   should leave the current photo open. Previous and Next provide the same
   operation and are disabled at the respective end; arrow keys on the
   Develop canvas use the same ordered identities.
2. Double-tap the photo to switch between 1:1 and Fit. At a zoomed scale,
   drag with a finger and Pencil to each edge; release a quickly moving
   contact to check momentum. Pinch at different points and check that the
   image follows the moving centroid. Lift one finger and move the other;
   the remaining contact must neither pan nor switch photos.
3. In portrait and both landscape orientations, use Magic Keyboard
   two-finger scroll with the pointer over the photo and verify pan
   directions. Pinch on the trackpad. Move the pointer over the adjustment
   list or gallery and scroll; those surfaces receive the scroll instead.
4. With the canvas focused, try Left/Right, Space (Fit/1:1) and Command Plus
   and Minus. Use Tab and Shift+Tab to reach controls, and Space or Enter
   to activate them. Enter an exact adjustment value and use arrow keys
   within that field. Check Escape dismisses adjustment help. Verify the
   native Files picker independently.
5. Change exposure, step to an adjacent photo, return, and exercise Undo.
   Rapidly step through several photos; the photo name, preview and edits
   must all correspond. Select Photos and check gallery scroll and selection.
6. When crop and brush controls are enabled, a single finger or Pencil
   belongs to the editing tool. Adding another touch cancels the pending
   tool gesture and starts a viewport transform. Lift both touches before
   starting another edit. Trackpad navigation remains available in tool
   modes. Exercise the crop and brush controls once their application
   work lands.

Run `cargo test --manifest-path ios/rust/Cargo.toml --test interaction` on the
host to exercise input arbitration, physical key events at the egui input
boundary, touch/mouse duplication, momentum, and touch-sized navigation
controls. The native bridge and device target compile independently. Physical
iPad Pencil and Magic Keyboard acceptance remains open until a recorded
hardware run. No additional parity gaps are excluded by this change.

### Simulator evidence

An isolated Debug build `87f4f731` ran on the iPad Air 11-inch (M4) simulator
with iPadOS 27.3. The Files picker imported the checksum-verified
`DSC00121.ARW`, `nikon_d2h.NEF` and three-frame `canon_r6ii_roll.CR3` into five
photo identities. A single tap opened frame #1, a horizontal swipe opened
frame #2, Next opened the final Sony photo and another leftward swipe stopped
at that end. Double-tap opened the 100% view of the Sony photo and a drag
panned within it. Simulator keyboard capture delivered Left to frame #2 at
100%, Space to Fit at 26%, and Command Equals/Minus to 32% and 26%.

An exposure drag on frame #2 reached +1.70 EV. Next opened the untouched Sony
photo at +0.00 EV. Swiping right reopened frame #2 with +1.70 EV and Undo
restored +0.00 EV. A Left key with the numeric exposure control focused kept
the same frame open. Return and Photos returned to the gallery, where Select
allowed two photos to be highlighted. Portrait and landscape layouts rendered
with the navigation controls outside the photograph and adjustment panel.
Actual Magic Keyboard trackpad pan/pinch, VoiceOver, Apple Pencil, and
multi-touch gestures require the physical acceptance run.

### Gallery library organization

The Library scope picker switches between all photos, catalog folders,
imports and albums. Folder scopes include subfolders. Import and album
labels use catalog aliases and membership. Search, filters and sort apply
within the selected scope, and Develop navigation follows the resulting
photo order. The scope count includes visible photos before cull filtering.

New album creates an empty album or includes the selected photos. Select
photos to add them to an album, remove them from the open album or add and
remove tags. Folder hide and restore require confirmation and have an undo
action. Hidden photos and their edits remain in the catalog. These actions
use the released collection and visibility schema. Shoot management still
requires the separately gated organization workflow.

Host tests use synthetic DNGs and verify recursive folders versus similarly
named sibling folders, import aliases, combined scope and rating filters,
empty albums, membership after renaming and moving originals, tag changes,
hide/restore and reopened catalog format. The catalog projection matches
the desktop folder tree for visible and hidden photos. Host egui tests
exercise album creation with keyboard text entry and folder hiding with
confirmation and undo, and render controls at 320, 768 and 1194 points.

The app also launched in an isolated iPadOS 27.3 A16 simulator with a
historical fixture migrated from format 7 to 8, containing two catalog
photos, separate folders, an import and an album. The Gallery rendered the
count and scope controls. The fixture originals were offline. Complete the
hands-on Files-backed album, folder and import scope switching, editing and
return navigation, hidden-folder restore, and touch/keyboard checks on iPad.
Grouping and the shoot workflow remain open. Folder identity follows the
stored catalog path. A Windows-style path without native parent components
is shown under Unknown folder until the catalog path is relinked.

### Crop and straighten simulator evidence

A unique Debug build ran on iPad (A16) with iPadOS 27.3, opening the
checksum-verified `DSC00121.ARW` fixture. The Crop tool exposed all eight
handles, dimmed the margin and retained the full oriented frame during
editing. A bottom-right drag resized the frame, Undo restored the full
frame, and Redo restored the drag. The 1:1 preset produced a square, the
straighten control rotated by 30 degrees, and rotating right exchanged the
source dimensions. Cancel restored the original 8640 × 5760 frame. A
second crop applied at 5976 × 4874; reopening Crop showed its saved framing.
Dragging the Ruler line set a 10.44-degree correction and device rotation
preserved that framing while switching from the bottom sheet to the side
panel. Screenshots with the private fixture are retained locally.

Repeat in an imported photo and verify catalog persistence on reopening.
Physical Pencil, multitouch and Magic Keyboard workflows require hardware
acceptance; the host interaction tests cover cancellation on a second touch,
keyboard scope, ratio constraints, ruler, orientation and gesture history.

The final build expanded the straighten rail to the panel width. Another
crop with a 6-degree correction applied at 5752 × 4440; Fit displayed the
settled photo and 1:1 refined to Native detail. Cropped intermediate scales
use the settled Fit texture until bounded reduced crop tiles are supported
(#990). A synthetic RAW worker test verifies native cropped tile dimensions
and data, and a temporary shared-catalog test verifies crop, rotate, cancel,
Undo and Redo after reopening SQLite.

### Develop Detail controls

The iPad Detail lens uses the shared sharpening and manual noise-reduction
parameter definitions, including fractional Radius, V2-only noise tuning,
and the same noise processing revisions as desktop. Legacy processing
options appear when the existing edit permits them. Recover fine detail
also checks the RAW sensor layout.

An iPadOS 27.3 simulator run (iPad A16) opened the verified 50 MP Sony RAW
in landscape, with the Detail lens showing Amount 40, Radius 1.0,
Detail 25 and Masking 0 on a side panel. Manual noise reduction was visible
below Sharpening. The core regression test verifies parameter ranges,
fractional values, noise revision updates and JSON round-trip. Gesture
acceptance, edge-mask preview, rendered reference comparisons for the new
controls and physical-device checks remain open.

Expensive sensor-preview rebuilds retain lifecycle cancellation. A subsequent
edit can supersede the result, though rebuilding the head for a legacy
processing switch may delay the newest preview until that preparation
finishes. Request-level cancellation needs a transactional head, renderer
and reduced-preview replacement so interrupted preparation cannot publish
inconsistent processing state.
## Portable-catalog host probes (#795)

The writable external-catalog host is an opt-in adapter. It creates no local
catalog copy and requires the opener to route all catalog operations and
workers through the portable session. Production Files selection, grant
persistence, app routing, and physical SSD validation remain gated.

Run the synthetic Rust host integration tests or package the two isolated
simulator probes. Select a dedicated test simulator and use its UUID for
`simulator`; the probes create their own temporary catalogs and require no RAW
samples or existing application data.

```sh
cargo test --locked --manifest-path ios/bridge/Cargo.toml --test portable_host
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
for suite in portable portable-native; do
  app=$(scripts/ios/simulator-app.sh "$suite")
  id="com.spiteroom.simulator-tests.$suite"
  xcrun simctl install "$simulator" "$app"
  xcrun simctl launch "$simulator" "$id"
  # After the probe finishes:
  result=$(xcrun simctl get_app_container "$simulator" "$id" data)/Documents
  cat "$result/engine-tests.log"
done
```

The Rust suite tests catalog edits and identity across close/reopen, original
loss independently of catalog loss, and worker drain. The native standalone
probe tests real iPadOS file coordination in its temporary app sandbox,
competing accessors, queued cancellation, and simulated application background
notifications. It uses a simulator-only local fixture entry point; security
scope from a valid Files-picked bookmark, actual app suspension, and direct
external-volume unplug/replug still require device validation.

Native coordination now uses bounded SQLite connections for every iPad
catalog operation and explicit write access intents for the catalog, WAL,
SHM, rollback and rename-journal paths, portable identity (including its
exclusive publication file), and lock paths, plus explicit resource
paths supplied using `with_catalog_declared`, `run_declared`, or
`read_declared_resources`. Unspecified scoped resource reads are refused.
Unstarted scoped worker tickets hold no grant, so revocation and clean close
can release the scope without waiting for a stale ticket to be dropped.
The ordinary-folder
simulator probe exercises competing writes to several of these files, including
while the app receives a simulated background notification. Presenters are
invalidated on resignation and unregistered on background; the active intent
interval remains held until its SQLite connection closes. Desktop sessions
retain their existing connection lifecycle.

Production activation remains gated. The native bookmark route additionally
requires local and removable volume resource flags. These flags do not prove
physical USB behavior. Existing ordinary directories are refused
until local external-volume capability, all resource storage paths, and the
scope of unknown future files are addressed. Operations that create additional
files, such as migration, renaming originals, or arbitrary resource generation,
require an explicit coordination design and must remain excluded from the
scoped UI route. A directory's own file
coordination does not protect its arbitrary children. The current package
probe is only a synthetic `.bundle`; a future `.rpecatalog` type would require
formal registration and desktop compatibility validation. No existing folder
is renamed or converted. Physical USB grants, unplug/replug, real suspension,
and background task expiration are still unverified.

### Manual Brush simulator evidence

On an isolated iPad Air 11-inch (M4), iPadOS 27.3, the checksum-verified
`DSC00121.ARW` fixture opened in Develop. Opening Masking and selecting Brush
left the mask list empty. A finger-simulated drag made a red coverage overlay
and created one Brush mask. Erase removed coverage from the upper part of the
stroke. One Undo restored that coverage, a second removed the new mask, and
two Redo actions restored the painted and erased coverage. Rotating the
simulator preserved the overlay and presented the brush options in two columns.
Changing Size and painting again produced a visibly narrower stroke. The
final compact layout exposes a visible scrollbar. Navigating to Adjustments
and setting local Exposure to +4 EV visibly brightened the painted portion
of the photo. The bracket-key commands are covered by host tests; the
simulator keyboard did not demonstrate a visible size change.

The host interaction tests cover pressure samples, continuous shared-rasterizer
coverage across sparse samples, cancellation on an additional contact, anchored
coordinates and brush size after recropping, one history step per completed
stroke, and catalog reopen, Undo and Redo. The input path batches all samples
delivered by winit for a frame. The current winit iOS backend does not expose
UIKit's additional historical coalesced samples. Real Apple Pencil pressure
and fine detail, physical multitouch navigation, Magic Keyboard and VoiceOver
require the hardware acceptance run.

### Geometric mask editing

The iPad Masking panel offers Linear, Radial and Rectangle tools. Drag to
place a component; subsequent gestures at the handles move, resize or rotate
the geometry. Two-finger gestures cancel the pending edit and navigate the
photo. The Components section supports selecting individual components,
adding, subtracting and intersecting geometric and brush components, component
and whole-mask inversion, feather steps, removal and mask/component order.
Placement and handle editing stage a draft until release, using existing
engine coverage against the component's authored crop. Host interaction tests
cover one-step undo, gesture cancellation and exact remapping of existing
component coordinates through a rotated crop. Device acceptance is pending.

A temporary Debug fixture opened the radial mask on the isolated iPad (A16)
simulator with the verified 50 MP RAW photo. The panel, tilted outer and inner
ellipse boundaries, and three handles rendered at fit scale. The offscreen
egui interaction test exercises component selection, both inversion controls,
component reordering and undo at 270- and 620-point panel widths. Physical
Pencil interaction and simulator touch placement still require acceptance.

### Files drag and drop (SYS-11)

Open Photos with Files beside Spiteroom in a multitasking window. Drag one
or more supported RAW files onto Photos. Dropping makes a copy in this
iPad's library for offline use. Open photos and Open folder use the existing
in-place Files picker. Copy to library opens the picker for offline copies.
If a provider exposes a folder, an image preview, a file URL without a RAW
file representation, or another unsupported representation, use the picker.

In Develop, choose Export JPEG and Continue. The JPEG ready sheet provides
a draggable named JPEG, Save to Files (the system document export picker),
and Share (the system activity sheet). Open Files beside Spiteroom and drag
the JPEG to a writable folder. The export is a copy of the rendered JPEG.
Close the sheet to return to Develop. The native export file provider can
serve the file after the drag ends, with expired files recovered on launch.

Host tests use generated DNG files. The
staged drop adapter verifies that only regular RAW copies inside its private
staging root are eligible, and that a provider lease keeps its file alive
until released. The catalog test drops two identical staged files, imports
one verified local original, removes temporary copies, preserves the source
bytes, and reopens its catalog. All 16 catalog session tests passed on the host. An
unsigned Debug build launched in an isolated iPad Air 11-inch (M4) simulator
with iPadOS 27.3. Photos showed Open folder, Open photos, Copy to library and
the copy instructions with an empty catalog. A separate native simulator probe
using the same export sheet code and a generated JPEG verified the light and
dark layouts. It invoked the drag delegate, dismissed the result sheet and
received the exact JPEG bytes from the retained item provider.
Run `cargo test --manifest-path
ios/rust/Cargo.toml --test catalog_session`.

The drop worker streams a provider's temporary file in 256 KiB chunks and
cancels before starting and between reads and writes. Cancel seals the local
copy admission gate, cleans up admitted transfers, and releases Photos even
if a cloud provider never responds. Late callbacks are discarded before any
file access. Card and drop copies probe the private, hash-verified bytes for
a readable RAW frame before publishing an
original or saving its registry binding. Generated JPEG and malformed RAW
fixtures confirm failed candidates create no registered original or durable
pending marker. The C-level copy test checks cancellation before and during
copying, exclusive destination creation and symlink refusal:

```sh
cc -std=c11 -Wall -Wextra -Werror -pthread ios/host/tests/drop_copy.c -o /tmp/spiteroom-drop-copy-test
/tmp/spiteroom-drop-copy-test
```

The native session regression uses generated bytes and an isolated booted
simulator. It checks a provider that never responds, cancellation with active
local work, late callbacks during a retry and successful retry completion:

```sh
sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
xcrun --sdk iphonesimulator clang -target arm64-apple-ios17.0-simulator \
  -isysroot "$sdk" -fobjc-arc -framework UIKit -framework Foundation \
  -framework UniformTypeIdentifiers ios/host/tests/drop_session.m \
  -o /tmp/spiteroom-drop-session-test
codesign --force --sign - /tmp/spiteroom-drop-session-test
xcrun simctl spawn "$sim" /tmp/spiteroom-drop-session-test
```

Physical iPad acceptance remains outstanding. Verify single and multiple RAW
file drags from Files across windows, duplicate detection, cancellation during
provider delivery and copying, folder and unsupported-format picker fallback,
and drag-out, Save to Files and Share using a generated photo. Check output
bytes and compare the original source paths and hashes before and after. Repeat
with a disconnected or evicted provider, and with keyboard and VoiceOver.

### Range mask refinement

The iPad Masking panel offers Luma, Red, Green and Blue channel gates and
percentage controls for the low and high cutoffs and range feather. Reset
removes the selected component's range gate. Color-dependent overlays use the
shared renderer's bounded Fit mask coverage so the gate has the same source
pixels and final crop as the displayed preview.

Host interaction tests exercise the range controls at 270- and 620-point
panel widths, including channel changes, cutoff and feather edits, reset,
undo, redo, selected-component isolation and catalog reopening. A synthetic
RAW worker test verifies exact coverage geometry and image identity with
and without coverage requested. The bounded core test verifies the
coverage uses the same image and stays within the Fit pixel budget.

A local iPad Pro 11-inch (M5) simulator running iPadOS 27.3 displayed the
verified DSC00121.ARW repository fixture with a preselected full-frame
rectangle and Green refinement (25–75%, 25% feather), using temporary startup
and scroll-state injection for visual review before the final collapsible
Refine header was added. The red overlay followed
actual image intensity, including branches and background detail. The
temporary fixture and startup code were removed. Touch, Pencil,
VoiceOver and sustained physical-device behavior await acceptance.

### Auto Mask brush edge guidance

In Masking, choose Brush, enable Auto Mask, and paint across an obvious color
edge. Start on one side and move the tip onto the other. The stroke uses the
color sampled at its first point. Switch Auto Mask off and paint a second
stroke; the first stroke retains its setting. Repeat with Erase on an existing
brush component. Undo and Redo each stroke, recrop the photo, and reopen the
saved recipe on desktop. Auto Mask uses the same vector recipe and shared
rasterizer on both platforms.

During a gesture the overlay displays the bounded geometric approximation
with an Approximate mask label. On release the bounded Fit worker calculates
pixel-aware coverage, showing Updating mask while the selected overlay is
pending. Native and reduced zoom tiles sample the same stroke reference color
even when its first point is outside the requested sensor window. Full-size
JPEG export uses the same bounded renderer. Engine verification is recorded in
[#1019](https://github.com/asheptunov/spiteroom/issues/1019).

The host tests exercise the actual switch at 270- and 620-point panel widths,
keyboard activation, help, mixed Paint and Erase history, canceled strokes,
reopened catalog recipes and stale overlay rejection. The worker test uses a
generated DNG with a sharp brightness edge to verify coverage with Auto Mask
off and on, Auto Mask erasure, JSON round-trip and normal render equality.

A Debug build with a temporary launch-only probe opened Masking on the
isolated iPad (A16), iPadOS 27.3 simulator using the checksum-verified 50 MP
Sony fixture. The probe created an Auto Mask brush with the normal gesture
path and displayed its selected coverage at Fit. The settled request was
2160 × 1440, with a sampled peak physical footprint of 247.0 MiB. The brush
switch and controls rendered in portrait. The probe is excluded from the
committed source. Repeat with direct touch, Apple Pencil, Magic Keyboard,
VoiceOver and sustained drawing on a physical iPad before marking parity
Matched. Private screenshots and the fixture are retained locally.

### Gallery comparison and review

Select two photos and open Compare for Split, Wipe (matching image proportions)
or Overlay. Select A or B and open its existing Develop editor to change the
saved recipe. Back returns to the pair and refreshes the edited preview. Review
starts with the selected photos or the current gallery order, with optional
auto-advance, Previous/Next, and Undo decision. The order is captured when Review
opens, so a rating or flag that changes filter membership cannot skip a photo.

Both views use one serialized RAW decode lane with a two-texture cache and a
1600-pixel maximum dimension. Gallery thumbnail and Develop workers drain
before the next lane begins. Each inspection render reads the photo's active
saved recipe, including the active version and a valid transferred AI Denoise
result. Missing or invalid denoise results display “Preview unavailable”.
Native-detail zoom is available
through Develop. The comparison surface itself displays the bounded Fit render.

The iPad A16 simulator on iPadOS 27.3 displayed populated Split and Review
views with verified `DSC08132.ARW` and `DSC00121.ARW` fixtures. A temporary
local startup hook opened each view for capture while the Mac was locked;
the hook is absent from the source. Host tests exercise filtered queue order,
marking and undo, failed writes, comparison geometry, and bounded edited RAW
previews. Interactive layout switching, edit handoff, touch and keyboard
workflows, and physical-device memory acceptance remain open.

### Unsaved Develop edits

Leaving a photo during a changed crop or masking session offers Apply, Discard
and Cancel. Each settled gesture saves to History; Discard writes an undoable
revert to the mode's entry settings. Cancel also preserves pending brush and
shape gestures, and Apply settles valid drafts before navigation. Failed writes retain the intended recipe
and History action for explicit Retry or Discard. The editor blocks navigation,
other editing actions and export until the failure is resolved.

The local iPad catalog publishes an in-memory recovery candidate during edits.
Scene resignation checkpoints it through an independent writer, with a UIKit
background task and atomic file replacement. Recovery checks the catalog file
identity, photo/frame, version and History base before prompting to retry or
discard. A changed or unreadable checkpoint offers Retry or explicit discard.
Checkpoint reads and cleanup run off the UI thread; failed cleanup after a
confirmed catalog save permits continued editing. Discarding unsaved edits
requires durable cleanup. If the catalog or photo identity changes during a
failed save, Discard closes the old editor. A replaced catalog requires reopening
the app before editing.
Catalog format and Develop process compatibility are unchanged.

Host tests inject failed History writes in generated catalogs, exercise exact
retry and discard, checkpoint/reopen and mismatch/corruption handling, and
simulate unavailable recovery storage, and block retries against newer History. Offscreen egui tests exercise the
leave-edit controls at 390- and 820-point widths, including undoable Crop and
Masking reverts, pending drafts, and Escape cancellation. The simulator-target application compiles. Physical background,
termination, restart, and external-catalog switch acceptance remain open;
the scoped SSD catalog host is still dormant.

Gallery recovery must resolve before a new Files drop or photo edit can start.
The Develop tools menu waits for an active brush or shape draft to finish.
Profile changes and explicit V2 upgrade settle any preceding adjustment first;
a failed save blocks the new action until resolved.

### Photo information and catalog tags

Open a photo in Develop and choose **Info** from the tools menu, or select
one photo in Library and choose **Info**. The Details tab displays the
recorded camera, lens, exposure, capture time, dimensions, file size, artist,
and copyright fields that are present in the catalog. Valid GPS coordinates
show a pin on a bundled map with no network request. A labeled Open in
OpenStreetMap button opens the browser and sends the shown coordinates only
when selected. Details can be viewed
from the catalog with an unavailable original.

The Rating & tags tab changes ratings, flags, color labels and individual
photo tags. Library selection supports batch tag changes. Manage tags opens
the catalog-wide rename and delete commands, each with a confirmation;
renaming to an existing tag merges memberships. Grid color labels include an
initial so they can be distinguished by text as well as color.

Host checks use generated catalog data and the actual Info and tag-manager
controls. Run `cargo test --manifest-path ios/rust/Cargo.toml --test interaction
photo_info`, and `cargo test --manifest-path ios/rust/Cargo.toml --test
gallery_scopes catalog_tag_management`. These checks exercise compact and
large layouts, stored EXIF and GPS, local map pixels, metadata persistence,
filters, confirmed catalog-wide tag changes, and cancellation. A mock native
link command checks explicit browser navigation using synthetic coordinates.
The iPad Air 11-inch (M4), iPadOS 27.3 simulator rendered both Info tabs from
an isolated synthetic catalog. Physical
keyboard, touch and accessibility acceptance is still pending.

### Native Files and share destinations (SYS-10, EXP-05)

Gallery's prepared export now offers Save to Files and Share JPEGs. Both use
native iPad controllers. The share sheet offers compatible recipients through
iPadOS. Each activity receives the rendered JPEG URLs from the isolated job
folder, with distinct filenames. A cancelled or failed activity returns to the
prepared result for retry. On successful completion the Gallery releases its
staged files. The Develop result retains its native Save to Files, Share and
drag actions.

On the isolated iPadOS 27.3 simulator named Spiteroom Batch Export Isolated
(A6422F64-BA01-4561-9B43-8F1831052510), the native probe for this change ran with
locally generated bytes. It checked both ordered JPEG URLs and contents,
activity completion callbacks for successful, cancelled and failed sharing,
late callback isolation and partial Files results. The original host tests checked
marker retention while pending, unchanged bytes through retry, completion
cleanup, unavailable presentation and refusal of outside-folder files,
RAW paths, symlinks and missing files. The probe did not deliver data to an
actual receiving app. Physical recipient handoff, keyboard and VoiceOver
acceptance remain open.

```sh
cargo test --locked --manifest-path ios/rust/Cargo.toml --test export_handoff
sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
xcrun --sdk iphonesimulator clang -target arm64-apple-ios17.0-simulator \
  -isysroot "$sdk" -fobjc-arc -framework UIKit -framework Foundation \
  -framework CoreGraphics -Wall -Wextra -Werror -Wno-unused-parameter \
  ios/host/tests/batch_destination.m -o /tmp/spiteroom-batch-destination-test
xcrun simctl spawn "$sim" /tmp/spiteroom-batch-destination-test
```

### Combined Gallery integration

The Photos view now keeps the Compare, Review and Settings actions alongside
metadata and native Files destinations. The Files picker and drop callbacks
reserve one import selection until Gallery consumes it. Drops are also gated
while an Info, Settings, organization or paste dialog is open, during export,
and while the scene is inactive. The Files picker handles native cancellation
and dismissal and ignores callbacks from an earlier presentation.

The combined iPad simulator app (code at `86b71426`, host checks at `48466c26`)
was built for an isolated iPad (A16), iPadOS 27.3 simulator
(`EA0D8962-597E-49FD-BABA-918911E85A28`). Two generated, locally managed
320 × 240 DNG originals rendered in the Photos grid with distinct filenames,
ratings, flag and text-backed color labels. The empty and populated Photos
screens displayed the native import choices and gallery actions. The native
drop-copy, drop-session and batch-destination probes passed with locally
generated test bytes on this simulator. Host checks of picker selection
admission, duplicated completion, culling, tags, comparison, and JPEG retention
across cancellation and retry passed across eight test suites (150 passed,
one private 50 MP RAW test ignored). Physical touch and Magic Keyboard
interaction, VoiceOver, Files multitasking, interruption and actual recipient
handoff are pending.

```sh
cargo test --locked --manifest-path ios/rust/Cargo.toml --test files_selection
```

A native presentation requires an attached foreground scene and a confirmed
presentation relationship. Refused presentations release the result for retry.
A scene disconnect ends the old native destination, dismisses its controller
and allows a new destination after reconnection. Backgrounding alone leaves the
activity pending. The prepared JPEGs and recovery marker survive Gallery's retry
or disposal if a disconnected recipient may still hold their URLs. The normal
launch recovery grace period applies. Native and Rust regression probes cover
refused presentation, disconnect with a pending activity, stale completion after
reconnect, and marker and byte retention after retry or report disposal.

### Local catalog backups

Open **Settings → Catalog backups** in the Gallery. Create a backup and select
Restore beside its date to return the local catalog and Files grants to that
point. Photos added and edits made since the chosen backup are removed from
the restored catalog. Restore confirmation creates a verified backup of the
current catalog first, which is also listed. Backups are private to the app's
Application Support directory. Only complete, atomically published backups are
listed. Each backup includes the database, device-local grant registry, and
verified camera profiles and creative looks. An interrupted restore replays
prepared file renames before opening either store, with no additional full
database copy required. Keep separate backups of
original photo files. The local original store and denoise attachments are
outside the catalog snapshot. Reopened grants still require ordinary original
verification. The backup lists sources that already lack a grant so the
photographer can reconnect those files after restoring. A nonempty local
catalog with no grant registry is refused until access is restored.

Host tests exercise an online SQLite snapshot containing saved versions,
History and named snapshots, a changed catalog and managed copies, interrupted
publication before and after each prepared database/registry rename, and
restoration of the safety backup. Tests simulate storage-full errors before
the restore intent and after installing a resource, reject a damaged backup
or missing source registry, block recoverable unresolved imports, allow
empty or damaged copy remnants, merge verified immutable editing resources,
and confirm that a completed copy outside the restored catalog is kept out
of automatic import. Unmatched registry entries require successful source
reconnection before backup or restore, since they represent imports that have
not committed. A roll with permanently unreadable frames can remain pending
when retry cannot finish the import. Explicit durable partial-import resolution
is tracked in [#1027](https://github.com/asheptunov/spiteroom/issues/1027).
Pending Develop recovery and output profile preparation must also finish
before a backup or restore starts. Offscreen interaction exercises Create,
Restore and Cancel at 300- and 820-point widths, including disabled actions.
The iPad simulator-target app
type-check passed. A temporary Debug startup probe on a dedicated iPad Air
11-inch (M4) simulator running iPadOS 27.3 displayed the backup list and restore
confirmation with two empty, synthetic catalog backups. The probe was removed
from the source before delivery. Native taps and keyboard input were not
exercised on that simulator.

Restoration requires a healthy current catalog that can produce a verified
safety backup. Rescue of a catalog that cannot open or pass integrity checks
requires a separate recovery design. Physical iPad termination, storage-full,
permissions, touch, keyboard and relaunch acceptance remains outstanding.
This feature uses the existing local catalog only, within shared formats 8/9.

### Remove photos from the catalog

Select photos in the Gallery and choose **Remove from catalog…**. Confirmation
lists the affected photo count, catalog edits and organization, preservation of
original files, and the recovery path. Restoring this backup rolls back later
catalog changes as well as recovering the removed photos. Each confirmed removal
creates a complete
private backup marked **Before removal** in Settings → Catalog backups. This uses
additional storage for the catalog and editing resources; all original files,
including private managed copies, are preserved. Backups are retained under the
same policy as manual backups. A failed pre-publication change leaves both live
stores, the selected batch, active library scope and undo state intact.

The operation stages the selected row removals and remaining Files bindings in
private app storage, then uses the same verified two-store installation and
startup replay as restore. Every binding candidate for a file survives as long
as the catalog contains a frame of that file, including a hidden frame. An
explicit empty registry can accompany remaining photos with missing bindings;
backups count those sources, while a missing registry file is refused for a
nonempty catalog. Completed private copies do not reimport during launch.
Opening or copying their originals again explicitly can create new catalog rows.

Synthetic host tests exercise multiple selected IDs, a duplicate selection ID,
hidden sibling frames, alternative offline grants, removal of the final frame,
restore of edits, History, snapshots, ratings, tags, albums and grants, and
reimport of identical original bytes. Interruption tests cover unpublished
staging, every durable database/registry installation boundary, and both marker
renames during finalization. A corrupt finalized-but-unacknowledged store blocks
reopening during worker recovery and startup, preserving the transaction and
rollback backup. Tests cover storage-full
failure, unresolved grants, pending published imports and pending edit recovery.
Offscreen Gallery controls exercise the confirmation's full consent text, Cancel,
Escape and captured selection at 300 and 820 points in dark and light appearances,
with keyboard Cancel and the single-photo footer at 240, 300 and 720 points in a
short landscape layout. The simulator-target
app type-check passed. Physical iPad interaction, scoped-storage acceptance and
native original deletion remain open under #366.

### RGB output soft proof (DEV-22)

In Develop, open **Tools → Soft proof** and choose an RGB ICC or ICM profile
from Files. The selected profile, Relative or Perceptual intent and proof
switch apply to the Develop session and follow the photo navigation. The
preview uses the shared ICC transform on unquantized sRGB rows in Fit,
reduced and native detail. Before comparison uses the same proof. Clipping,
scopes and mask coverage use the ordinary sRGB pixels. JPEG export uses its
own sRGB profile; custom output export is tracked by EXP-04.

An isolated iPad (A16) simulator on iPadOS 27.3
(`BDF6F774-2CDE-464C-9B4D-52F85C620B12`) ran the proof engine test with a
locally generated 256 × 192 DNG and a deliberately narrow RGB profile. The
bounded fit pair and native and reduced tiles matched the shared full-render
pixel references exactly. All proof engine fixtures are generated during the
run. The host also checked touch-sized proof controls at 240, 300 and 600
points, keyboard activation, profile load errors, explicit alternate intent,
independent picker callbacks, stale render rejection, edit history, mask
coverage and byte-identical JPEG exports with proof enabled or disabled.
At code revision `b25df2f9`, the four iPad host suites passed 137 tests
(eight sample-dependent checks ignored). The Debug application built and
launched to the empty Photos view on the isolated simulator. Physical iPad
Files picking, display accuracy, touch, accessibility and sustained proof
performance still require acceptance.

Profile preparation cancellation also passed a synthetic native host probe
and Rust request tests. A waiting provider can be canceled independently of
Develop or another scene request. Late callbacks cannot expose a canceled
profile, and the scope stays open for an accessor already using it until
that accessor completes.

After integrating pending-edit recovery, code revision `975aa1cd` passed
193 host tests across the combined iPad interaction, catalog, render and
picker suites, with eight sample-dependent tests ignored. Proof selection
requires a saved edit and published recovery state before presenting Files.
The new tests cover failed saves, durable checkpoint cleanup, an interrupted
worker and switching away from a draft mask. The iPad target type-check also
passed.

```sh
xcrun clang -fobjc-arc -framework Foundation -Wall -Wextra -Werror \
  ios/bridge/tests/read_scope_cancel.m -o /tmp/spiteroom-read-scope-cancel
/tmp/spiteroom-read-scope-cancel
cargo test --locked --manifest-path ios/bridge/Cargo.toml --release --test lifecycle
cargo test --locked --manifest-path ios/rust/Cargo.toml --release \
  --test interaction --test render_worker --test proof_engine --test files_selection
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
app=$(scripts/ios/simulator-app.sh proof)
xcrun simctl install "$sim" "$app"
xcrun simctl launch "$sim" com.spiteroom.simulator-tests.proof
result=$(xcrun simctl get_app_container "$sim" com.spiteroom.simulator-tests.proof data)/Documents
cat "$result/engine-tests.log"
```

### Rename a private original (LIB-14)

In Photos, select one photo copied to this iPad, then choose **Rename original…**.
Enter a new name without its extension and confirm the resulting filename.
The original and either conventional XMP sidecar are renamed together. Every
catalogued roll frame reflects the renamed local file. Separately granted
Files copies are retained. The operation reserves the whole private file
family, so collisions, ambiguous companions, changed bytes, linked files, and
case-only names are refused before publication. The app serializes the task
with import, export, catalog backups and removal.

The private rename intent stores names and verified file identities in the
registered hash directory. It completes on startup after an interruption,
even if the app's private storage root moved or was copied with new file
identifiers. Each file must have one exact recorded name and matching size and SHA-256.
The synced completion receipt acknowledges the three durable stores before
optional cleanup, so a final cleanup interruption cannot misreport success.
A conflicting or unverified recovery closes access to the library until it
can be resolved. Restoring a
catalog backup taken before the rename repairs existing local bindings in the
restore stage using a unique verified file in the same hash directory. The
archived backup is retained byte-for-byte.

Generated host fixtures exercise interrupted publication and replay, roll
catalog rows, both XMP conventions, the original hash, external grant
retention, collisions, changed and linked files, backup recovery, confirmation
and the local-copy prerequisite at compact and wide widths. A custom Gallery
shortcut is tested while the filename field or rename confirmation owns focus:

```sh
cargo test --locked --manifest-path ios/rust/Cargo.toml --test catalog_session
python3 scripts/ios/run_parity.py /tmp/ipad-rename-original --capability LIB-14
```

The Debug running app at revision `d7f414fd` was exercised on an isolated
portrait iPad (A16) simulator running iPadOS 27.3. A generated two-photo
catalog with synthetic XMP and RAW-name XMP sidecars was copied into the
separate synthetic application container. Select, cancel, reopen, type and
confirm renamed `Synthetic Coast.dng` to `Synthetic Coast Renamed.dng`.
The filename and selection appeared immediately in Photos and the new name
survived relaunch. The registry binding and catalog path pointed to the new
filename. Both DNG SHA-256 values and all sidecar bytes matched their inputs,
and catalog asset metadata, edits, history, tags and collection memberships
were identical before and after. The old file family and completed intent
were absent. Host dialog tests cover light and dark compact/wide layouts,
while the simulator walkthrough visually checked the dark confirmation and
filename field. No physical iPad or external drive was used.

Batch rename, case-only rename, external Files rename, folder reorganization
and physical-device acceptance remain open in LIB-14.

### Copy originals to a Files folder (LIB-15)

In Photos, select the originals and choose **Copy originals to folder**.
Choose one destination folder in Files. A selected RAW roll contributes one
physical file, including all its frames. Copies include the original bytes and
metadata. A duplicate name receives a numbered suffix. The operation needs
space on the iPad for one temporary original at a time, and enough space in
the destination for the completed copies. The result lists failed originals
and counts copies skipped when copying is cancelled. Originals are published
under their final filenames only through an exclusive atomic rename. Choose a
different folder when its filesystem or Files provider lacks this operation.

Synthetic host checks exercise same-folder copies, collisions, byte and
timestamp verification, selection deduplication, catalog and registry
invariance, damaged sources, disappearing destinations, low-space messages,
cancellation and independent Files picker routing. Shared publication tests
also simulate an unsupported exclusive rename and replacement of the private
staging path, confirming that an existing file is preserved:

```sh
cargo test --locked --manifest-path ios/rust/Cargo.toml --test copy_originals --test files_selection
cargo test --locked -p rpe-catalog --lib file_ops::publish::tests
python3 scripts/ios/run_parity.py /tmp/ipad-copy-originals --capability LIB-15
```

On a dedicated synthetic iPad simulator, the native destination-scope probe
checks the selected folder path and rejects a different folder or a file as a
write destination. The existing source read path still admits a file.

```sh
xcrun --sdk iphonesimulator clang -target arm64-apple-ios17.0-simulator \
  -fobjc-arc -Wall -Wextra -Werror ios/bridge/tests/destination_scope.m \
  -framework Foundation -o /tmp/ipad-destination-scope
xcrun simctl spawn "$simulator" /tmp/ipad-destination-scope
```

On an isolated iPad (A16) iPadOS 27.3 simulator, the Debug application
opened a generated two-photo managed catalog. Both selected DNGs were copied
through the native Files folder picker to On My iPad. Cancelling the first
picker preserved both selected photos. Repeating the copy created `-1`
suffixes while preserving all earlier copies and matching source SHA-256
hashes. With one original temporarily offline, the result reported one copy
and one failed original, and the Files provider contained only the one new
copy. The registry bytes and the logical SQLite catalog dump were identical
before and after copying. The synthetic original was restored afterward.

Moving originals and physical iPad acceptance across external drives and
Files providers remain open in LIB-15.

### Keyboard shortcut settings (SYS-02)

In Photos, open Settings and select Customize next to Keyboard shortcuts.
The editor shares desktop's semantic keyboard binding identifiers, defaults and
conflict validation for the actions that are routed on iPad. Change or clear a
binding, then Apply to save it in the app's preferences. Undo and Redo,
photo navigation, zoom, brush size, crop actions, ratings, flags and labels
have configurable keyboard bindings where supported. Escape cancels crop and
dismisses dialogs. Tab and Shift+Tab traverse controls, and Enter activates a
focused control. iPadOS reserves some chords. Native Command input and
unmodified text use the same semantic dispatch without taking shortcuts from a
focused text field.

The host `keyboard-shortcuts` and `review-keyboard` parity checks cover the
shared defaults, reserved input, context conflicts, duplicate key/text event
suppression, focus, brush and crop scoping, capture, cancellation, preference
roundtrip, reset and review undo. Offscreen editor tests use 320, 768 and
1194-point layouts and interface scales from 1.0 to 1.2.

On January 2, 2027, the Debug simulator build at revision `c2cd2ff8` ran on a
dedicated iPad (A16), iPadOS 27.3, with a new empty catalog. XCTest taps opened
Settings and Customize. The editor captured Command+E and Clear showed
Unassigned. Attempting to assign Command+Y to Undo displayed the conflict with
Redo's alternate binding. Applying Command+E and relaunching restored the
custom binding on-screen. Reset defaults asked for confirmation, restored
Command+Z, and Apply returned to Settings. The synthetic app container's saved
preferences contained 35 rows, with Undo at Command+Z and Redo at
Command+Shift+Z. The final editor used left-aligned action labels and fixed
footer actions outside the scrolling list. A separate touch run cleared Undo,
confirmed Discard changes and reopened the unchanged Cmd+Z binding.
Synthesized Escape did not reach capture in the simulator, including with
UIKit Escape priority enabled. Host input tests verify Escape cancellation,
and the editor offers a visible Cancel action while capturing.

The follow-up review narrowed the keyboard section headings to the commands
served by each view. The host tests exercise the first raw input hook after a
popup opens. They verify that Review, Develop, Crop and Photos defer keyboard
commands to the popup. Review tests also feed repeated key-down events
without a release and verify that a cull decision advances exactly one photo.
A new press after release can advance again. UIKit can synthesize a complete
press/release pair for each callback, so those events do not establish how a
physical held key repeats.

Physical Magic Keyboard acceptance still needs a populated catalog, including
executing remapped actions, keyboard traversal, text editing, modifier and
repeat handling, and VoiceOver. Custom trackpad/mouse modifier gestures and
desktop semantic actions with no iPad keyboard route remain open. SYS-01 and
SYS-02 are Partial.
