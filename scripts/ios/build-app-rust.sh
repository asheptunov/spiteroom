#!/bin/bash
# Called by the Xcode build phase. Cargo owns incremental compilation and caching.
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
manifest="$root/ios/rust/Cargo.toml"

case "${PLATFORM_NAME:?Xcode must select an SDK}" in
    iphoneos) rust_target=aarch64-apple-ios ;;
    iphonesimulator) rust_target=aarch64-apple-ios-sim ;;
    *) echo "Unsupported iOS platform: $PLATFORM_NAME" >&2; exit 1 ;;
esac
if [[ "${ARCHS:?Xcode must select an architecture}" != arm64 ]]; then
    echo "Spiteroom iPad builds require arm64 (Apple silicon simulator or device)" >&2
    exit 1
fi

# Both configurations use the optimized renderer. Debug affects native diagnostics
# and fixture packaging; Release remains representative of production performance.
cargo build --locked --manifest-path "$manifest" --release --target "$rust_target"
target_dir=$(cargo metadata --locked --no-deps --format-version 1 --manifest-path "$manifest" \
    | /usr/bin/python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
archive="$target_dir/$rust_target/release/libspiteroom_ios.a"
output="${DERIVED_FILE_DIR:?Xcode must supply a derived files directory}/rust"
mkdir -p "$output"
# Preserve the output timestamp if Cargo did not rebuild, avoiding redundant links.
if ! cmp -s "$archive" "$output/libspiteroom_ios.a"; then
    cp "$archive" "$output/libspiteroom_ios.a"
fi
