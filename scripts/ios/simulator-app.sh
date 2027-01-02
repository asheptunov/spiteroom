#!/usr/bin/env bash
# Package a Rust engine test as an app for manual installation on an iOS simulator.
set -euo pipefail

blocked() {
    printf '[ios] BLOCKED: %s\n' "$1" >&2
    exit 3
}

suite=${1:-}
case "$suite" in
    catalog)
        package=rpe-catalog
        test_name=catalog_suite
        app_name=SpiteroomCatalogTests
        ;;
    parity)
        package=rpe-core
        test_name=parity_samples
        app_name=SpiteroomParityTests
        ;;
    develop)
        package=rpe-core
        test_name=develop_recipe_parity
        app_name=SpiteroomDevelopParityTests
        ;;
    proof)
        package=spiteroom-ios
        test_name=proof_engine
        app_name=SpiteroomProofTests
        ;;
    portable)
        package=spiteroom-ios-bridge
        test_name=portable_host
        app_name=SpiteroomPortableHostTests
        ;;
    portable-native)
        app_name=SpiteroomPortableScopeProbe
        ;;
    *)
        printf 'Usage: %s {catalog|parity|develop|proof|portable|portable-native}\n' "$0" >&2
        exit 2
        ;;
esac

[[ $(uname -sm) == 'Darwin arm64' ]] || blocked "The simulator test apps require an Apple-silicon Mac."
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
sdk=$(xcrun --sdk iphonesimulator --show-sdk-path) ||
    blocked "Select full Xcode with DEVELOPER_DIR to use the simulator SDK."
target=aarch64-apple-ios-sim
installed=$(rustup target list --installed) || blocked "Install the pinned Rust toolchain."
grep -Fxq "$target" <<<"$installed" || blocked "Install the Rust target with: rustup target add $target"

output=$(mktemp -d "${TMPDIR:-/tmp}/spiteroom-ios-$suite.XXXXXX")
app="$output/$app_name.app"
mkdir -p "$app/samples"
# Portable-host and proof tests generate every fixture in their temporary sandbox.
if [[ "$suite" != portable && "$suite" != portable-native && "$suite" != proof ]]; then
    # Select the relevant entries from the existing fixture checksum manifest.
    if [[ "$suite" == catalog ]]; then
        pattern='^(DSC00121\.ARW|DSC08132\.ARW|canon_r6\.CR3|canon_r6ii_roll\.CR3)$'
    elif [[ "$suite" == develop ]]; then
        pattern='^DSC00121\.ARW$'
    else
        pattern='^DSC00121(\.ARW$|-lightroom-defaults-rendered\.jpg$|-lr-)'
    fi
    awk -v pattern="$pattern" '$2 ~ pattern' scripts/fixture-checksums.sha256 > "$output/fixtures.sha256"
    if ! (cd samples && shasum -a 256 -c "$output/fixtures.sha256") >&2; then
        blocked "Prepare the required fixtures with RPE_REQUIRE_SAMPLES=1 scripts/fetch-sample.sh."
    fi
    while read -r _ name; do
        cp "samples/$name" "$app/samples/"
    done < "$output/fixtures.sha256"
    if [[ "$suite" == catalog ]]; then
        cp -R crates/rpe-catalog/tests/fixtures "$app/fixtures"
    fi
fi

minimum_os=14.0
xcrun --sdk iphonesimulator clang -target "arm64-apple-ios$minimum_os-simulator" \
    -isysroot "$sdk" -Wall -Wextra -Werror -fobjc-arc -c scripts/ios/simulator-log.m \
    -o "$output/log.o"
if [[ "$suite" == portable-native ]]; then
    xcrun --sdk iphonesimulator clang -target "arm64-apple-ios$minimum_os-simulator" \
        -isysroot "$sdk" -Wall -Wextra -Werror -fobjc-arc -DSPITEROOM_CATALOG_SCOPE_TEST \
        scripts/ios/portable-scope-probe.m ios/bridge/CatalogScope.m "$output/log.o" \
        -framework Foundation -framework UIKit -lsqlite3 -o "$app/EngineTests"
elif [[ "$suite" == portable ]]; then
    # Compile and link the real native directory and source scope adapters;
    # the host lifecycle tests use synthetic grants in this isolated app.
    for source in Scope CatalogScope; do
        xcrun --sdk iphonesimulator clang -target "arm64-apple-ios$minimum_os-simulator" \
            -isysroot "$sdk" -Wall -Wextra -Werror -fobjc-arc -c "ios/bridge/$source.m" \
            -o "$output/$source.o"
    done
    cargo rustc --locked --manifest-path ios/bridge/Cargo.toml --test "$test_name" --target "$target" -- \
        -C "link-arg=$output/log.o" -C "link-arg=$output/Scope.o" -C "link-arg=$output/CatalogScope.o" \
        -C link-arg=-framework -C link-arg=Foundation -C link-arg=-framework -C link-arg=UIKit \
        -C "link-arg=-Wl,-map,$output/link.map"
elif [[ "$suite" == proof ]]; then
    cargo rustc --locked --release --manifest-path ios/rust/Cargo.toml --test "$test_name" --target "$target" -- \
        -C "link-arg=$output/log.o" -C link-arg=-framework -C link-arg=Foundation \
        -C "link-arg=-Wl,-map,$output/link.map"
else
    cargo rustc --locked --release -p "$package" --test "$test_name" --target "$target" -- \
        -C "link-arg=$output/log.o" -C link-arg=-framework -C link-arg=Foundation \
        -C "link-arg=-Wl,-map,$output/link.map"
fi
if [[ "$suite" != portable-native ]]; then
    # The linker map names the exact binary, even if Cargo retains previous builds.
    executable=$(LC_ALL=C awk '/^# Path: / { print substr($0, 9); exit }' "$output/link.map")
    cp "$executable" "$app/EngineTests"
fi

cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>CFBundleDisplayName</key><string>$app_name</string>
<key>CFBundleExecutable</key><string>EngineTests</string>
<key>CFBundleIdentifier</key><string>com.spiteroom.simulator-tests.$suite</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleName</key><string>$app_name</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
<key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>MinimumOSVersion</key><string>$minimum_os</string>
<key>UIFileSharingEnabled</key><true/>
<key>LSSupportsOpeningDocumentsInPlace</key><true/>
</dict></plist>
PLIST
if [[ "$suite" == portable-native ]]; then
    plutil -insert UIApplicationSceneManifest -xml '<dict><key>UIApplicationSupportsMultipleScenes</key><false/></dict>' "$app/Info.plist"
fi
codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf '%s\n' "$app"
