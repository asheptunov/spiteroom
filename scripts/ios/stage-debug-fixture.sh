#!/bin/bash
# Optional developer-only asset; never fetched automatically or included in Release.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
name=DSC00121.ARW
output="${TARGET_BUILD_DIR:?}/${UNLOCALIZED_RESOURCES_FOLDER_PATH:?}/$name"
source="$root/ios/app/Local/$name"

if [[ "$CONFIGURATION" != Debug || "${SPITEROOM_DEBUG_FIXTURE:-NO}" != YES ]]; then
    rm -f "$output"
    exit 0
fi
if [[ ! -f "$source" ]]; then
    echo "Missing debug fixture: $source. See docs/ios/BUILD.md." >&2
    exit 1
fi
expected=$(awk -v name="$name" '$2 == name {print $1}' "$root/scripts/fixture-checksums.sha256")
actual=$(/usr/bin/shasum -a 256 "$source" | awk '{print $1}')
if [[ -z "$expected" || "$actual" != "$expected" ]]; then
    echo "Debug fixture checksum mismatch: $name" >&2
    exit 1
fi
mkdir -p "$(dirname "$output")"
if ! cmp -s "$source" "$output"; then
    cp "$source" "$output"
fi
