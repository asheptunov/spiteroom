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
# doesn't verify, the script hard-errors. A fixture that is merely absent is a
# soft warning, unless RPE_REQUIRE_SAMPLES is set: then the first file that
# cannot be fetched stops the run with an error.
#
# Files that are not in samples/ yet are first copied from another worktree of
# this clone when one has them, then downloaded several at a time:
#
#   RPE_FIXTURE_JOBS=8         downloads running at once
#   RPE_FIXTURE_ATTEMPTS=3     tries per file
#   RPE_FIXTURE_STALL_SECS=20  give up on a try that receives nothing for this long
#   RPE_FIXTURE_MAX_SECS=600   give up on a try that takes longer than this
#   RPE_FIXTURE_REUSE=0        never copy from another worktree (always off in CI)
#
# Adding or replacing a fixture: upload/replace the asset on the
# '$RELEASE_TAG' release, then regenerate the manifest in the SAME PR:
#   scripts/fetch-sample.sh --write-manifest
# and commit the updated scripts/fixture-checksums.sha256. A format's
# extension also needs adding to FORMATS below if it's new.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEFAULT_REPO="$(python3 "$REPO_ROOT/scripts/brand.py" --get services.github_owner 2>/dev/null || true)/$(python3 "$REPO_ROOT/scripts/brand.py" --get services.github_repo 2>/dev/null || true)"
[[ "$DEFAULT_REPO" != "/" ]] || DEFAULT_REPO="asheptunov/spiteroom"
REPO="${GITHUB_REPOSITORY:-$DEFAULT_REPO}"
RELEASE_TAG="test-fixtures"
DEST_DIR="$REPO_ROOT/samples"
MANIFEST="$REPO_ROOT/scripts/fixture-checksums.sha256"
JOBS="${RPE_FIXTURE_JOBS:-8}"
ATTEMPTS="${RPE_FIXTURE_ATTEMPTS:-3}"
RETRY_DELAY="${RPE_FIXTURE_RETRY_DELAY:-1}"
STALL_SECS="${RPE_FIXTURE_STALL_SECS:-20}"
MAX_SECS="${RPE_FIXTURE_MAX_SECS:-600}"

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

# Print the sha256 of each argument, one per line and in order, from a single
# process: a fork per file is slow on Windows Git Bash.
sha256_all() {
  local hash _rest
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$@"
  else
    shasum -a 256 "$@"
  fi | while read -r hash _rest; do
    printf '%s\n' "${hash#\\}" # sha256sum marks an escaped file name with a backslash
  done
}

# stop_process PID: end a download, forcibly if it ignores the first request.
stop_process() {
  local pid="$1" tries=0
  kill "$pid" 2>/dev/null || true
  while kill -0 "$pid" 2>/dev/null && [[ $tries -lt 10 ]]; do
    sleep 0.2
    tries=$((tries + 1))
  done
  kill -9 "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

# download_asset NAME DIR LOG: download one asset into DIR, leaving gh's own
# output (or why we stopped it) in LOG. The main limit is on time without
# progress, so a large file on a slow line can finish while a stalled one is
# dropped. A polling loop, because macOS has no timeout(1).
download_asset() {
  local name="$1" dir="$2" log="$3"
  local pid size last_size=0 started="$SECONDS" progressed="$SECONDS" checked="$SECONDS"
  gh release download "$RELEASE_TAG" --repo "$REPO" --pattern "$name" --dir "$dir" \
    </dev/null >"$log" 2>&1 &
  pid=$!
  download_pid="$pid"
  while kill -0 "$pid" 2>/dev/null; do
    sleep 0.2
    [[ "$SECONDS" -ne "$checked" ]] || continue
    checked="$SECONDS"
    size=0
    [[ ! -f "$dir/$name" ]] || size="$(wc -c <"$dir/$name" | tr -d ' ')"
    if [[ "$size" != "$last_size" ]]; then
      last_size="$size"
      progressed="$SECONDS"
    fi
    if [[ $((SECONDS - progressed)) -ge "$STALL_SECS" ]]; then
      stop_process "$pid"
      echo "timed out: no data for ${STALL_SECS}s (stopped at $last_size bytes)" >"$log"
      return 1
    fi
    if [[ $((SECONDS - started)) -ge "$MAX_SECS" ]]; then
      stop_process "$pid"
      echo "timed out: not finished after ${MAX_SECS}s" >"$log"
      return 1
    fi
  done
  wait "$pid" || return 1
  [[ -f "$dir/$name" ]] || { echo "gh reported success but wrote no file" >"$log"; return 1; }
}

# fetch_one NAME HASH NOTE: download, verify and install one file. HASH "-"
# accepts any content (--write-manifest). Runs in its own process under xargs,
# so the outcome is reported through a marker file in $RPE_FETCH_WORK.
fetch_one() {
  local name="$1" expected="$2" note="$3"
  local part="$RPE_FETCH_WORK/files/$name" log="$RPE_FETCH_WORK/log/$name"
  local attempt=1 mismatches=0 actual reason
  while :; do
    rm -f "$part"
    if download_asset "$name" "$RPE_FETCH_WORK/files" "$log"; then
      actual="$(sha256_of "$part")"
      if [[ "$expected" == "-" || "$actual" == "$expected" ]]; then
        # Only a verified file is renamed into samples/, so an interrupted run
        # never leaves a partial one there.
        mv -f "$part" "$DEST_DIR/$name" || return 1
        : >"$RPE_FETCH_WORK/ok/$name"
        echo "fetched: $name$note"
        return 0
      fi
      mismatches=$((mismatches + 1))
      reason="checksum mismatch"
      # Wrong bytes twice means the asset changed, not that the network failed.
      if [[ $mismatches -ge 2 ]]; then
        printf 'error: checksum mismatch for %s%s\n  expected: %s\n  actual:   %s\n' \
          "$name" "$note" "$expected" "$actual" >&2
        break
      fi
    else
      reason="$(tr '\r\n' '  ' <"$log")"
    fi
    if [[ $attempt -ge "$ATTEMPTS" ]]; then
      echo "error: could not fetch '$name' after $attempt attempt(s): $reason" >&2
      break
    fi
    echo "retrying '$name' (attempt $attempt of $ATTEMPTS failed: $reason)" >&2
    sleep $((attempt * RETRY_DELAY))
    attempt=$((attempt + 1))
  done
  rm -f "$part"
  [[ $mismatches -eq 0 ]] || : >"$RPE_FETCH_WORK/mismatch/$name"
  return 1
}

# fetch_all: run fetch_one for every NAME HASH NOTE triple on stdin
# (NUL-separated), $JOBS at a time. xargs rather than background jobs: bash 3.2
# has no `wait -n`, and background jobs of a script ignore Ctrl-C.
fetch_all() {
  xargs -0 -n 3 -P "$JOBS" bash "$REPO_ROOT/scripts/fetch-sample.sh" --fetch-one || true
}

make_work_dir() {
  # Inside samples/ so that installing a file is a rename, not a copy.
  RPE_FETCH_WORK="$(mktemp -d "$DEST_DIR/.fetch.XXXXXX")"
  export RPE_FETCH_WORK
  trap 'rm -rf "$RPE_FETCH_WORK"' EXIT
  trap 'exit 130' HUP INT TERM
  mkdir "$RPE_FETCH_WORK/files" "$RPE_FETCH_WORK/log" "$RPE_FETCH_WORK/ok" \
    "$RPE_FETCH_WORK/mismatch"
}

if [[ "${1:-}" == "--fetch-one" ]]; then
  shift
  # The download is a background job, which would outlive a Ctrl-C otherwise.
  download_pid=""
  trap '[[ -z "$download_pid" ]] || kill "$download_pid" 2>/dev/null; exit 130' HUP INT TERM
  if fetch_one "$@"; then exit 0; fi
  # 255 tells xargs to start nothing more: when every fixture is required, one
  # failure already decides the run.
  [[ -z "${RPE_REQUIRE_SAMPLES+x}" ]] || exit 255
  exit 1
fi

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
  make_work_dir
  for name in "${assets[@]}"; do
    printf '%s\0-\0 (for manifest)\0' "$name"
  done | fetch_all
  for name in "${assets[@]}"; do
    if [[ ! -f "$RPE_FETCH_WORK/ok/$name" ]]; then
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
  while IFS= read -r actual_hash; do
    present_actual+=("$actual_hash")
  done < <(sha256_all "${present_paths[@]}")
fi

# What is absent or no longer verifies, as three parallel arrays (bash 3.2 has
# no associative ones).
needed=()
needed_hashes=()
needed_notes=()
p_idx=0
i=0
while [[ $i -lt ${#manifest_names[@]} ]]; do
  name="${manifest_names[$i]}"
  expected_hash="${manifest_hashes[$i]}"
  note=" (freshly downloaded)"
  if [[ $p_idx -lt ${#present_indices[@]} && ${present_indices[$p_idx]} -eq $i ]]; then
    actual_hash="${present_actual[$p_idx]:-}"
    p_idx=$((p_idx + 1))
    if [[ "$actual_hash" == "$expected_hash" ]]; then
      i=$((i + 1))
      continue
    fi
    echo "checksum mismatch for cached '$name', re-fetching" >&2
    rm -f "$DEST_DIR/$name"
    note=" (after re-fetch)"
  fi
  needed+=("$name")
  needed_hashes+=("$expected_hash")
  needed_notes+=("$note")
  i=$((i + 1))
done

# reuse_from DIR: copy the needed files that DIR has into samples/ and drop them
# from the needed list. The copy is what gets hashed, not the original, so a
# file another lane is still writing cannot slip through. A real copy, never a
# hard link: lanes must not share a writable file.
reuse_from() {
  local dir="$1" idx=0 pos=0 hash
  local names=() hashes=() notes=() found=() copies=() good=() actual=()
  while [[ $idx -lt ${#needed[@]} ]]; do
    if [[ -f "$dir/${needed[$idx]}" ]]; then
      found+=("$dir/${needed[$idx]}")
      copies+=("$RPE_FETCH_WORK/files/${needed[$idx]}")
    fi
    idx=$((idx + 1))
  done
  [[ ${#found[@]} -gt 0 ]] || return 0
  if ! cp "${found[@]}" "$RPE_FETCH_WORK/files/"; then
    echo "WARNING: could not copy fixtures from $dir" >&2
    rm -f "${copies[@]}"
    return 0
  fi
  while IFS= read -r hash; do
    actual+=("$hash")
  done < <(sha256_all "${copies[@]}")
  idx=0
  while [[ $idx -lt ${#needed[@]} ]]; do
    hash=""
    if [[ $pos -lt ${#copies[@]} && "${copies[$pos]}" == "$RPE_FETCH_WORK/files/${needed[$idx]}" ]]; then
      hash="${actual[$pos]:-}"
      pos=$((pos + 1))
    fi
    if [[ "$hash" == "${needed_hashes[$idx]}" ]]; then
      good+=("$RPE_FETCH_WORK/files/${needed[$idx]}")
    else
      names+=("${needed[$idx]}")
      hashes+=("${needed_hashes[$idx]}")
      notes+=("${needed_notes[$idx]}")
    fi
    idx=$((idx + 1))
  done
  [[ ${#good[@]} -gt 0 ]] || return 0
  mv -f "${good[@]}" "$DEST_DIR/"
  copied=$((copied + ${#good[@]}))
  echo "copied: ${#good[@]} verified fixture(s) from $dir"
  # The +-expansion keeps bash 3.2's `set -u` from rejecting an empty array.
  needed=(${names[@]+"${names[@]}"})
  needed_hashes=(${hashes[@]+"${hashes[@]}"})
  needed_notes=(${notes[@]+"${notes[@]}"})
}

copied=0
if [[ ${#needed[@]} -gt 0 ]]; then
  make_work_dir
  if [[ "${RPE_FIXTURE_REUSE:-1}" != 0 && -z "${CI:-}" ]]; then
    while IFS= read -r tree; do
      tree="${tree%$'\r'}"
      [[ -d "$tree/samples" && ! "$tree/samples" -ef "$DEST_DIR" ]] || continue
      reuse_from "$tree/samples"
      [[ ${#needed[@]} -gt 0 ]] || break
    done < <(git -C "$REPO_ROOT" worktree list --porcelain 2>/dev/null | sed -n 's/^worktree //p')
  fi
fi
if [[ ${#needed[@]} -gt 0 ]]; then
  echo "downloading ${#needed[@]} fixture(s), up to $JOBS at a time"
  i=0
  while [[ $i -lt ${#needed[@]} ]]; do
    printf '%s\0%s\0%s\0' "${needed[$i]}" "${needed_hashes[$i]}" "${needed_notes[$i]}"
    i=$((i + 1))
  done | fetch_all
  i=0
  while [[ $i -lt ${#needed[@]} ]]; do
    name="${needed[$i]}"
    if [[ -f "$RPE_FETCH_WORK/ok/$name" ]]; then
      fetched=$((fetched + 1))
    elif [[ -f "$RPE_FETCH_WORK/mismatch/$name" || "${needed_notes[$i]}" == *re-fetch* ]]; then
      mismatched_hard+=("$name")
    else
      missing+=("$name")
    fi
    i=$((i + 1))
  done
fi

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
copied_note=""
[[ $copied -eq 0 ]] || copied_note=", $copied copied from other worktrees"
echo "fixtures verified: $verified/${#manifest_names[@]} ($fetched newly fetched$copied_note) in $DEST_DIR"
echo "formats present: $present_formats/${#FORMATS[@]}"
echo "unmanaged local files: $unmanaged (left untouched)"
if [[ ${#missing_formats[@]} -gt 0 ]]; then
  echo "WARNING: no fixture for: ${missing_formats[*]} (their format's tests will skip)" >&2
fi
if [[ ${#missing[@]} -gt 0 ]]; then
  if [[ -n "${RPE_REQUIRE_SAMPLES+x}" ]]; then
    echo "error: RPE_REQUIRE_SAMPLES is set but ${#missing[@]} fixture(s) are missing: ${missing[*]}" >&2
    exit 1
  fi
  echo "WARNING: missing fixtures: ${missing[*]} (their tests will skip)" >&2
fi
