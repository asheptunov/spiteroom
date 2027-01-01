#!/usr/bin/env bash
# Optional local check for the iOS engine targets.
set -euo pipefail

blocked() {
    printf '[ios] BLOCKED: %s\n' "$1" >&2
    exit 3
}

[[ $(uname -s) == Darwin ]] || blocked "iOS cross-checks require macOS and Xcode."

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
command -v xcrun >/dev/null || blocked "Install Xcode and select its developer directory."
command -v rustup >/dev/null || blocked "Install rustup and the repository's pinned toolchain."

for sdk in iphoneos iphonesimulator; do
    xcrun --sdk "$sdk" --show-sdk-path >/dev/null ||
        blocked "The $sdk SDK is unavailable. Select full Xcode with DEVELOPER_DIR."
done

targets=(aarch64-apple-ios aarch64-apple-ios-sim)
installed=$(rustup target list --installed) ||
    blocked "Install the Rust toolchain pinned in rust-toolchain.toml."
for target in "${targets[@]}"; do
    grep -Fxq "$target" <<<"$installed" ||
        blocked "Install both Rust targets with: rustup target add ${targets[*]}"
done

status=0
for target in "${targets[@]}"; do
    printf '[ios] Checking %s\n' "$target"
    cargo check --locked -p rpe-core -p rpe-catalog --target "$target" || status=$?
done
exit "$status"
