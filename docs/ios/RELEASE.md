# Internal iPad TestFlight release

Internal TestFlight is the authorized distribution channel after verification
of the candidate build and enrollment in the paid Apple Developer Program.
The desktop release workflow remains separate. `rpe-update` is excluded from
the iPad app. TestFlight provides beta installation and updates through the
system distribution channel.

## Release readiness

Before distribution, collect the following evidence for the exact candidate
commit on `main` and retain it with the local archive.

- The [parity inventory](parity.md) records acceptance and exclusions. Complete
  the open release-critical verification in #357, including physical input and
  device-specific behavior.
- Decision D-16 requires released Windows, macOS and iPad readers before any
  catalog or saved-edit format upgrade can be enabled. Keep existing formats
  readable without forced migration. Verify the same copied catalog and edit
  state with the released readers. A reader promised for a later build does
  not satisfy this requirement.
- Verify a clean install, import from Files, Develop edits, Undo/Redo, export
  and a terminated/reopened catalog on a physical iPad. Use expendable test
  copies for compatibility and upgrade verification. Record the build number,
  device, OS, catalog format, recipe process version and results without
  including private photos or catalog content in shared evidence.
- Complete the privacy review below and the archive packaging checks. Use an
  Xcode and iOS SDK version accepted by App Store Connect at upload time.

## Privacy and app resources

The app uses a 1024 × 1024 opaque universal iOS asset-catalog icon and an
empty system launch screen configuration. Xcode compiles the icon variants.
Confirm the archive contains the compiled iPad icon assets and validate the
app in Organizer before distribution. The photo-library permission in
`ios/app/Info.plist` is add-only for exports. Files import uses user-selected
URLs through the system document picker. Tracking is outside the app scope.

The checked-in `ios/app/PrivacyInfo.xcprivacy` contains the declarations
supported by source and two unsigned development archives from base
`6745f2ad`, the second with the then-uncommitted privacy manifest and Xcode
resource changes. This investigation is evidence for the declarations, not
acceptance of a future release candidate.
The app's preferences, catalogs and photo processing are local. The archived
executable links Apple system frameworks only; Rust dependencies (including
SQLite) are statically linked. The source inspection and executable import
inspection found no app network transfer, tracking or collection behavior.
Apple-managed TestFlight diagnostics are outside the app's own data flows.
The manifest declares no tracking and no app-collected data.

| Required-reason category | Evidenced reason and use |
| --- | --- |
| File timestamp | `C617.1` covers app-container catalogs, originals, temporary copies and exported-file cleanup. `3B52.1` covers metadata of originals the user grants through Files. `card_copy.rs`, `render_export.rs`, `file_ops/darwin.rs` and the catalog import paths read size, identity and modification date. |
| System boot time | `35F9.1` covers elapsed-time measurement and timers in `render.rs`, `render_detail.rs`, `app.rs` and `bench.rs`, plus the Metal presentation timer in `wgpu-hal` 29.0.3. |
| Disk space | **Blocked by #1010**. The archived executable imports `statfs` and `fstatfs`. `file_ops/darwin.rs` uses filesystem type for identity stability; bundled `libsqlite3-sys` 0.39.1 uses filesystem type and read-only flags for locking. None of Apple's available disk-space reasons covers this use. |

The pending batch export PR #1006 checks staging capacity through `statvfs`
and returns an insufficient-space error when the check fails. Once that
code is merged, add `E174.1` for this distinct write-capacity use and check
that the manifest matches the linked executable. That reason does not
resolve #1010. Apple DTS specifically addresses SQLite filesystem-type and
locking uses in the linked discussion below.

Resolve #1010 before distribution by eliminating the filesystem-type and
SQLite locking calls to `statfs` and `fstatfs`, or by obtaining an approved
reason from Apple that explicitly covers those uses. Record the mitigation
and the corresponding catalog, file-identity and device acceptance results.
The preflight must pass against the resulting archive; update its symbol
check only if an approved replacement rationale requires it. Re-audit every
remaining required-reason import and declaration. Check `xcrun nm -u` on
the archived executable and `xcrun otool -L` for linked libraries. Review source call sites and linked SDKs, including preferences,
active keyboard APIs, storage access, networking, diagnostics and data flow.
Record any new declaration's rationale and confirm the manifest is copied
into the app bundle. Repeat when the linked code or dependencies change.

- [Apple required-reason API categories](https://developer.apple.com/documentation/bundleresources/app-privacy-configuration/nsprivacyaccessedapitypes/nsprivacyaccessedapitype)
- [Apple approved API reasons](https://developer.apple.com/documentation/bundleresources/app-privacy-configuration/nsprivacyaccessedapitypes/nsprivacyaccessedapitypereasons)
- [Apple DTS guidance on SQLite filesystem APIs](https://developer.apple.com/forums/thread/861564)

## Local archive and inspection

Use the repository's pinned Rust toolchain, full Xcode and the device target
from [BUILD.md](BUILD.md). The source of the marketing version is the root
workspace Cargo.toml, the same version used by desktop packaging. Choose a
positive integer build number higher than every upload for that version in
App Store Connect. The Xcode project defaults are development-only. The
following commands use the workspace version without changing release metadata.

Use a fresh checkout of the candidate commit, outside existing development
build directories. Record `git rev-parse HEAD`, verify it matches the
approved candidate on `main`, and confirm `git status --porcelain` is empty
before archiving. Record the exact archive path, expected bundle ID, version,
build number and SHA-256 of its app executable alongside the commit. Repeat
these checks for the signed archive used for distribution, and verify its
identity and packaging with the commands below. Set `build` to the chosen number. Choose a unique local
archive directory with no private inputs. The unsigned archive command can be
used before enrollment to exercise packaging independently of provisioning.

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
export PATH=/opt/homebrew/bin:$PATH
version=$(python3 scripts/ios/release_preflight.py version)
build=1
archive_dir=$(mktemp -d /tmp/spiteroom-ipad-archive.XXXXXX)
archive="$archive_dir/Spiteroom.xcarchive"
xcodebuild -project ios/app/Spiteroom.xcodeproj -scheme Spiteroom \
  -configuration Release -destination 'generic/platform=iOS' \
  -derivedDataPath "$archive_dir/DerivedData" -archivePath "$archive" \
  MARKETING_VERSION="$version" CURRENT_PROJECT_VERSION="$build" \
  INFOPLIST_FILE=Info.plist SPITEROOM_DEBUG_FIXTURE=NO \
  CODE_SIGNING_ALLOWED=NO archive
python3 scripts/ios/release_preflight.py verify "$archive" --build "$build"
```

Use Python 3.11 or newer for the inspection script. It checks archived bundle
identity, version, build, device family, architecture, assets, permissions,
fixture names and hashes, imported filesystem APIs, and privacy manifest
structure and evidenced declarations. The unresolved filesystem-type calls
from #1010 fail inspection even with a packaged manifest. It does not replace
the privacy review, code-signature verification, Organizer validation or
hardware acceptance. The unsigned archive is for local inspection only.

Keep `ios/app/Local`, private RAW fixtures, fixture catalog data, signing files
and archived app outputs out of version control and distribution. The Debug
fixture stage is configured to remove the staged RAW from Release builds.

## Signed archive and internal distribution

Proceed only after the account holder completes enrollment and all readiness
checks pass. In Xcode select the paid team through automatic signing using an
ignored `ios/app/Local/Signing.xcconfig`. Register `dev.spiteroom.ios` (or an
explicitly chosen permanent bundle identifier) with that team. Confirm the
App Store Connect app record uses the same identifier. Use the account
holder's chosen metadata and complete Apple's agreements and privacy details.
Do not place account credentials, distribution certificates or signing
material in the repository.

Repeat the local archive command with signing enabled by omitting
`CODE_SIGNING_ALLOWED=NO`, choosing a new archive directory and providing the
same verified version and build number. If a different permanent bundle ID
was explicitly selected, use it consistently and pass `--bundle-id` to the
inspection command. Verify the signed app before opening Organizer:

```sh
python3 scripts/ios/release_preflight.py verify "$archive" --build "$build"
codesign --verify --deep --strict "$archive/Products/Applications/Spiteroom.app"
open "$archive"
```

In Organizer, validate the archive for distribution and review any reported
signing, asset, privacy or other errors. Select Distribute App, then
**TestFlight Internal Only**. Preserve the verified version and build number.
Upload to the linked app record and wait until App Store Connect finishes
processing. Do not select external testing, public distribution or review
submission. Address validation failures locally before retrying.

In App Store Connect, create an internal tester group, add authorized App
Store Connect users, and select the processed build marked Internal. Add
short testing instructions describing the verified workflows and any shipped
limitations. Testers accept the invitation through TestFlight and install the
build on their iPad. Confirm the approved build number and first-launch
behavior and collect the acceptance evidence. On the next verified internal
build, update through TestFlight and confirm existing settings, library and
Develop state survive. This installation and update run remain outstanding
until enrollment and distribution are completed.

- [Apple archive and distribution instructions](https://developer.apple.com/documentation/xcode/distributing-your-app-for-beta-testing-and-releases)
- [Apple internal tester setup](https://developer.apple.com/help/app-store-connect/test-a-beta-version/add-internal-testers)
