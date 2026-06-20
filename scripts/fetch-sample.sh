#!/usr/bin/env bash
# Fetch the RAW test fixture used by decode/render E2E tests.
#
# The fixture is a real photo stored as an asset on a PRIVATE GitHub Release in
# this repo. It is only downloadable with repo access; in CI we use the built-in
# GITHUB_TOKEN (no AWS keys or hand-managed secrets). Locally, an authenticated
# `gh` works too. Tests that need it are gated on its presence, so this is a
# best-effort fetch: if it fails, those tests skip rather than error.
set -euo pipefail

REPO="${GITHUB_REPOSITORY:-asheptunov/raw-photo-editor}"
RELEASE_TAG="test-fixtures"
FIXTURE="DSC00121.ARW"
DEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/samples"

mkdir -p "$DEST_DIR"

if [[ -f "$DEST_DIR/$FIXTURE" ]]; then
  echo "fixture already present: $DEST_DIR/$FIXTURE"
  exit 0
fi

echo "downloading fixture $FIXTURE from $REPO release '$RELEASE_TAG'..."
if gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "$FIXTURE" --dir "$DEST_DIR"; then
  echo "fixture ready: $DEST_DIR/$FIXTURE"
else
  echo "WARNING: could not fetch fixture; decode/render E2E tests will skip." >&2
fi
