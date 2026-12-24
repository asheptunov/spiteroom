#!/usr/bin/env bash
# Fetch and verify the RAW test fixtures used by decode/render E2E tests, plus
# named companion fixtures (the Lightroom-rendered reference for the parity
# gate).
#
# Fixtures are real photos stored as assets on a PRIVATE GitHub Release in this
# repo — one small file per supported format (ARW, CR2, CR3, NEF, RAF, DNG, …),
# plus specific named files. They're only downloadable with repo access; in CI
# we use the built-in GITHUB_TOKEN (no AWS keys or hand-managed secrets).
# Locally, an authenticated `gh` works too. Tests that need them are gated on
# presence, so a fixture that is simply absent (no local copy, download
# failed) makes its checks skip (see crates/rpe-core/tests/decode_formats.rs)
# rather than erroring. CI jobs that fetch fixtures set RPE_REQUIRE_SAMPLES so
# fixture-gated tests fail instead of skipping when a fetch silently broke.
#
# Every file listed in the manifest (scripts/fixture-checksums.sha256) is
# sha256-verified, whether freshly downloaded or already cached — a corrupt or
# partial file left over from a previous run is detected, not silently reused.
# On a checksum mismatch the file is deleted and re-fetched once; if it still
# doesn't verify, the script hard-errors (this is different from a fixture
# being absent, which stays a soft warning).
#
# Adding or replacing a fixture: upload/replace the asset on the
# '$RELEASE_TAG' release, then regenerate the manifest in the SAME PR:
#   scripts/fetch-sample.sh --write-manifest
# and commit the updated scripts/fixture-checksums.sha256. A format's
# extension also needs adding to FORMATS below if it's new.
set -euo pipefail

REPO="${GITHUB_REPOSITORY:-asheptunov/spiteroom}"
RELEASE_TAG="test-fixtures"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST_DIR="$REPO_ROOT/samples"
MANIFEST="$REPO_ROOT/scripts/fixture-checksums.sha256"

# Formats we claim to support, used only to report per-extension presence
# below. RAF is Fuji X-Trans (non-Bayer) — the case that exercises the
# generalized demosaic beyond a 2×2 mosaic. The manifest also carries named,
# non-format-generic fixtures: parity reference renders paired with a
# specific RAW (crates/rpe-core/tests/parity_samples.rs), the D810 sRAW
# (decodes to 3 components/pixel, not a mosaic — pins the cpp/is_renderable
# split in decode_formats.rs), and the R6 II roll (a 3-frame RAW-burst-style
# container — pins multi-frame import in roll_import.rs). See
# samples/SOURCES.md for provenance.
FORMATS=(ARW CR2 CR3 NEF RAF DNG)

mkdir -p "$DEST_DIR"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

# Lowercase a string. Portable stand-in for bash 4's ${var,,}, which errors as a
# "bad substitution" on the bash 3.2 that macOS ships — the default interpreter
# for a local `scripts/ci-local.sh` run.
lc() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]'
}

# gh release download refuses to overwrite an existing file without
# --clobber, so callers must remove a stale/corrupt file before re-fetching.
download_asset() {
  local name="$1"
  gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "$name" --dir "$DEST_DIR" 2>/dev/null
}

if [[ "${1:-}" == "--write-manifest" ]]; then
  echo "samples dir: $DEST_DIR"
  echo "querying release assets: $RELEASE_TAG ($REPO)"
  # Read one asset name per line. A `read` loop rather than `mapfile -t`, which
  # is a bash 4 builtin absent from macOS's bash 3.2.
  assets=()
  while IFS= read -r asset_name; do
    assets+=("$asset_name")
  done < <(gh release view "$RELEASE_TAG" --repo "$REPO" --json assets --jq '.assets[].name')
  if [[ ${#assets[@]} -eq 0 ]]; then
    echo "error: no assets found on release '$RELEASE_TAG'" >&2
    exit 1
  fi
  # Always re-fetch from the release, even if a same-named file already sits
  # in $DEST_DIR: a stale local copy of a since-replaced asset must not get
  # hashed into the "ground truth" manifest.
  for name in "${assets[@]}"; do
    echo "fetching for manifest: $name"
    rm -f "$DEST_DIR/$name"
    if ! download_asset "$name"; then
      echo "error: failed to download '$name' while writing manifest" >&2
      exit 1
    fi
  done
  tmp_manifest="$(mktemp)"
  for name in "${assets[@]}"; do
    printf '%s  %s\n' "$(sha256_of "$DEST_DIR/$name")" "$name" >>"$tmp_manifest"
  done
  LC_ALL=C sort -k2 "$tmp_manifest" -o "$tmp_manifest"
  mv "$tmp_manifest" "$MANIFEST"
  echo "wrote manifest: $MANIFEST (${#assets[@]} assets)"
  exit 0
fi

echo "samples dir: $DEST_DIR"

if [[ ! -f "$MANIFEST" ]]; then
  echo "error: fixture manifest not found: $MANIFEST" >&2
  exit 1
fi

# Compares the freshly (re)fetched $dest against $expected_hash: reports and
# counts a match, or deletes the bad file and queues a hard error. Shared by
# both the "was missing" and "was cached but mismatched" branches below,
# which differ only in how many attempts led here and their log message.
report_fetch_result() {
  local name="$1" dest="$2" expected_hash="$3" log_prefix="$4"
  local actual_hash
  actual_hash="$(sha256_of "$dest")"
  if [[ "$actual_hash" == "$expected_hash" ]]; then
    echo "fetched: $name$log_prefix"
    fetched=$((fetched + 1))
    return 0
  fi
  rm -f "$dest"
  echo "error: checksum mismatch for $name$log_prefix" >&2
  echo "  expected: $expected_hash" >&2
  echo "  actual:   $actual_hash" >&2
  mismatched_hard+=("$name")
  return 1
}

manifest_names=()
manifest_hashes=()
fetched=0
missing=()
mismatched_hard=()

while IFS= read -r line; do
  # Strip a trailing \r defensively (manifest may be read on a Windows
  # checkout with CRLF line endings even though it's committed with LF).
  line="${line%$'\r'}"
  [[ -z "$line" ]] && continue
  expected_hash="${line%%  *}"
  name="${line#*  }"
  manifest_names+=("$name")
  manifest_hashes+=("$expected_hash")
done <"$MANIFEST"

# Batch-hash every already-present fixture in a single sha256sum/shasum call
# instead of spawning sha256sum+awk per file (77x2 forks on Windows Git Bash).
present_indices=()
present_paths=()
i=0
while [[ $i -lt ${#manifest_names[@]} ]]; do
  dest="$DEST_DIR/${manifest_names[$i]}"
  if [[ -f "$dest" ]]; then
    present_indices+=("$i")
    present_paths+=("$dest")
  fi
  i=$((i + 1))
done

present_actual=()
if [[ ${#present_paths[@]} -gt 0 ]]; then
  if command -v sha256sum >/dev/null 2>&1; then
    hash_out="$(sha256sum "${present_paths[@]}")"
  else
    hash_out="$(shasum -a 256 "${present_paths[@]}")"
  fi
  while read -r actual_hash _rest; do
    actual_hash="${actual_hash#\\}"
    present_actual+=("$actual_hash")
  done <<EOF
$hash_out
EOF
fi

p_idx=0
i=0
while [[ $i -lt ${#manifest_names[@]} ]]; do
  name="${manifest_names[$i]}"
  expected_hash="${manifest_hashes[$i]}"
  dest="$DEST_DIR/$name"

  if [[ $p_idx -lt ${#present_indices[@]} && ${present_indices[$p_idx]} -eq $i ]]; then
    actual_hash="${present_actual[$p_idx]}"
    p_idx=$((p_idx + 1))
    if [[ "$actual_hash" == "$expected_hash" ]]; then
      i=$((i + 1))
      continue
    fi
    echo "checksum mismatch for cached '$name', re-fetching" >&2
    rm -f "$dest"
    if download_asset "$name"; then
      report_fetch_result "$name" "$dest" "$expected_hash" " (after re-fetch)" || true
    else
      echo "error: checksum mismatch for '$name' persisted after re-fetch (re-download failed)" >&2
      echo "  expected: $expected_hash" >&2
      mismatched_hard+=("$name")
    fi
  else
    if download_asset "$name"; then
      report_fetch_result "$name" "$dest" "$expected_hash" " (freshly downloaded)" || true
    else
      missing+=("$name")
      echo "WARNING: no fixture '$name' (its tests will skip)" >&2
    fi
  fi
  i=$((i + 1))
done

if [[ ${#mismatched_hard[@]} -gt 0 ]]; then
  echo "error: unresolved checksum mismatches: ${mismatched_hard[*]}" >&2
  exit 1
fi

# Per-format presence, derived from the manifest (not a directory glob) so a
# personal same-extension file in samples/ no longer masks the canonical
# fixture failing to fetch. Lowercase all present extensions in one `tr` call
# instead of spawning `tr` inside the FORMATS x manifest_names nested loop.
present_exts=$'\n'
for name in "${manifest_names[@]}"; do
  if [[ -f "$DEST_DIR/$name" ]]; then
    present_exts+="${name##*.}"$'\n'
  fi
done
present_exts_lc=$'\n'"$(printf '%s' "$present_exts" | tr '[:upper:]' '[:lower:]')"$'\n'
formats_lc="$(printf '%s\n' "${FORMATS[@]}" | tr '[:upper:]' '[:lower:]')"
present_formats=0
missing_formats=()
fmt_i=0
while IFS= read -r ext_lc; do
  [[ -n "$ext_lc" ]] || continue
  case "$present_exts_lc" in
    *$'\n'"$ext_lc"$'\n'*) present_formats=$((present_formats + 1)) ;;
    *) missing_formats+=("${FORMATS[$fmt_i]}") ;;
  esac
  fmt_i=$((fmt_i + 1))
done <<EOF
$formats_lc
EOF

manifest_set=$'\n'
for name in "${manifest_names[@]}"; do
  manifest_set+="$name"$'\n'
done

unmanaged=0
for path in "$DEST_DIR"/*; do
  [[ -e "$path" ]] || continue
  base="${path##*/}"
  case "$manifest_set" in
    *$'\n'"$base"$'\n'*) ;;
    *) unmanaged=$((unmanaged + 1)) ;;
  esac
done

verified=$((${#manifest_names[@]} - ${#missing[@]}))
echo "fixtures verified: $verified/${#manifest_names[@]} ($fetched newly fetched) in $DEST_DIR"
echo "formats present: $present_formats/${#FORMATS[@]}"
echo "unmanaged local files: $unmanaged (left untouched)"
if [[ ${#missing_formats[@]} -gt 0 ]]; then
  echo "WARNING: no fixture for: ${missing_formats[*]} (their format's tests will skip)" >&2
fi
if [[ ${#missing[@]} -gt 0 ]]; then
  echo "WARNING: missing fixtures: ${missing[*]} (their tests will skip)" >&2
fi
