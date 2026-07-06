#!/usr/bin/env bash
# Fetch the RAW test fixtures used by decode/render E2E tests, plus named
# companion fixtures (the Lightroom-rendered reference for the parity gate).
#
# Fixtures are real photos stored as assets on a PRIVATE GitHub Release in this
# repo — one small file per supported format (ARW, CR2, CR3, NEF, RAF, DNG, …),
# plus specific named files. They're only downloadable with repo access; in CI
# we use the built-in GITHUB_TOKEN (no AWS keys or hand-managed secrets).
# Locally, an authenticated `gh` works too. Tests that need them are gated on
# presence, so this is a best-effort fetch: a missing fixture makes its checks
# skip (see crates/rpe-core/tests/decode_formats.rs), it never errors. CI jobs
# that fetch fixtures set RPE_REQUIRE_SAMPLES so fixture-gated tests fail
# instead of skipping when a fetch silently broke.
#
# Adding a format: upload one small sample of it to the '$RELEASE_TAG' release
# (any filename with the right extension) and add the extension to FORMATS below.
set -euo pipefail

REPO="${GITHUB_REPOSITORY:-asheptunov/raw-photo-editor}"
RELEASE_TAG="test-fixtures"
DEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/samples"

# One fixture per format we claim to support. RAF is Fuji X-Trans (non-Bayer) —
# the case that exercises the generalized demosaic beyond a 2×2 mosaic.
FORMATS=(ARW CR2 CR3 NEF RAF DNG)

# Exact-name fixtures that aren't "any file of a format": reference renders
# paired with a specific RAW (see crates/rpe-core/tests/parity_samples.rs), and
# behavioral edge cases (the D810 sRAW decodes to 3 components/pixel, not a
# mosaic — it pins the `cpp`/is_renderable split in decode_formats.rs; the
# R6 II roll is a 3-frame RAW-burst-style container — it pins multi-frame
# import in roll_import.rs, see samples/SOURCES.md for how it was built).
NAMED=(
  "DSC00121-lightroom-defaults-rendered.jpg"
  "DSC08132.ARW"
  "DSC08132-lightroom-defaults-rendered.jpg"
  "nikon_d810_sraw.NEF"
  "canon_r6ii_roll.CR3"
)

mkdir -p "$DEST_DIR"

# Do we already have a file with this extension (either case)? (One glob per
# compgen call: a multi-pattern `ls` fails whenever any single pattern has no
# match, misreporting present fixtures as missing.)
have_ext() {
  local lc
  lc="$(echo "$1" | tr '[:upper:]' '[:lower:]')"
  compgen -G "$DEST_DIR/*.$1" >/dev/null || compgen -G "$DEST_DIR/*.$lc" >/dev/null
}

present=0
missing=()
for ext in "${FORMATS[@]}"; do
  if have_ext "$ext"; then
    echo "present: .$ext"
    present=$((present + 1))
    continue
  fi
  lc="$(echo "$ext" | tr '[:upper:]' '[:lower:]')"
  fetched=0
  for pat in "*.$ext" "*.$lc"; do
    if gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "$pat" --dir "$DEST_DIR" 2>/dev/null; then
      fetched=1
      break
    fi
  done
  if [[ $fetched -eq 1 ]]; then
    echo "fetched: .$ext"
    present=$((present + 1))
  else
    missing+=("$ext")
  fi
done

for name in "${NAMED[@]}"; do
  if [[ -f "$DEST_DIR/$name" ]]; then
    echo "present: $name"
    continue
  fi
  if gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "$name" --dir "$DEST_DIR" 2>/dev/null; then
    echo "fetched: $name"
  else
    echo "WARNING: no fixture '$name' (the parity gate's tests will skip)" >&2
  fi
done

# Slider-sweep reference renders: compact PNGs prepared from the Lightroom
# single-slider exports by crates/rpe-core/examples/prep_reference.rs (see
# samples/SOURCES.md). Fetched as one glob; they gate the sweep half of the
# parity test (crates/rpe-core/tests/parity_samples.rs).
if ls "$DEST_DIR"/DSC00121-lr-*.png >/dev/null 2>&1; then
  echo "present: DSC00121-lr-*.png (slider-sweep references)"
elif gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "DSC00121-lr-*.png" --dir "$DEST_DIR" 2>/dev/null; then
  echo "fetched: slider-sweep references"
else
  echo "WARNING: no slider-sweep references (the sweep parity checks will skip)" >&2
fi

echo "fixtures ready: $present/${#FORMATS[@]} formats in $DEST_DIR"
if [[ ${#missing[@]} -gt 0 ]]; then
  echo "WARNING: no fixture for: ${missing[*]} (their format's tests will skip)" >&2
fi
