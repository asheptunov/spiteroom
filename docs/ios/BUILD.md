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
setup is a later phase.

## Verify Files access

On an iPad simulator, download a test RAW through Safari into Files Downloads.
Open the app, choose Open folder, select Downloads, and open a photo. Repeat
with Open photos and select the same file. The library contains one photo.
Terminate and relaunch, select the saved photo and verify its dimensions and
preview. Rename the test original in Files, relaunch and open the original.
Select the renamed file through Open photos and verify one library entry.

The simulator exercised a 54.2 MB Sony ARW (8640 × 5760 pixels), selected from
Downloads as a folder and individual file; the hash-based registry retained
one identity and the renamed file rendered. Physical external drives, card
ingest and iCloud eviction remain outstanding. The device-local Files registry
is a preliminary source registry; shared catalog integration belongs to the
location-model decision in #361.
