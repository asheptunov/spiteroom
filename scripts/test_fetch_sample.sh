#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
failures=()

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

check() {
	local name="$1" expected="$2"
	shift 2
	set +e
	"$@" >"$tmp/out" 2>"$tmp/err"
	local status=$?
	set -e
	if [[ $status -ne $expected ]]; then
		failures+=("$name: expected $expected, got $status")
		printf -- '--- stdout ---\n%s\n--- stderr ---\n%s\n' "$(cat "$tmp/out")" "$(cat "$tmp/err")" >&2
	fi
}

check_contains() {
	local name="$1" file="$2" needle="$3"
	if ! grep -Fq -- "$needle" "$file"; then
		failures+=("$name: missing '$needle' in $file")
	fi
}

check_not_contains() {
	local name="$1" file="$2" needle="$3"
	if grep -Fq -- "$needle" "$file"; then
		failures+=("$name: unexpectedly found '$needle' in $file")
	fi
}

sha256_of() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | awk '{print $1}'
	else
		shasum -a 256 "$1" | awk '{print $1}'
	fi
}

# Builds a throwaway repo skeleton with fetch-sample.sh, a manifest, and a
# stub `gh` whose download/view behavior is driven entirely by files under
# $dir/gh-control (so each test can steer it without env leaking between
# `check` invocations run in a subshell).
new_repo() {
	local dir="$1"
	mkdir -p "$dir/scripts" "$dir/samples" "$dir/bin" "$dir/gh-control/fail" "$dir/gh-control/corrupt" "$dir/gh-control/calls"
	cp "$repo_root/scripts/fetch-sample.sh" "$dir/scripts/fetch-sample.sh"
	chmod +x "$dir/scripts/fetch-sample.sh"

	# gh-control/payload/<name> holds the "good" bytes gh serves for <name>.
	# gh-control/fail/<name>, if present, makes the download for <name> fail.
	# gh-control/corrupt/<name>, if present, makes the download for <name>
	# write garbage instead of the good payload.
	# gh-control/calls/<name> accumulates one line per download attempt, so
	# tests can assert exact call counts (e.g. the one-retry bound).
	mkdir -p "$dir/gh-control/payload"
	cat >"$dir/bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
control="$GH_CONTROL_DIR"

if [[ "$1" == "release" && "$2" == "view" ]]; then
	cat "$control/asset-list.txt"
	exit 0
fi

if [[ "$1" == "release" && "$2" == "download" ]]; then
	pattern=""
	dest=""
	shift 2
	while [[ $# -gt 0 ]]; do
		case "$1" in
		--pattern) pattern="$2"; shift 2 ;;
		--dir) dest="$2"; shift 2 ;;
		*) shift ;;
		esac
	done
	name="$pattern"
	echo "1" >>"$control/calls/$name"
	if [[ -f "$control/fail/$name" ]]; then
		exit 1
	fi
	if [[ -f "$control/corrupt/$name" ]]; then
		printf 'corrupt-bytes-not-matching-manifest' >"$dest/$name"
		exit 0
	fi
	if [[ -f "$control/payload/$name" ]]; then
		cp "$control/payload/$name" "$dest/$name"
		exit 0
	fi
	exit 1
fi

exit 1
SH
	chmod +x "$dir/bin/gh"
}

# Writes a manifest entry (and the matching good payload) for a fixture name
# with the given content; returns nothing, mutates the repo dir in place.
add_fixture() {
	local dir="$1" name="$2" content="$3"
	printf '%s' "$content" >"$dir/gh-control/payload/$name"
	local hash
	hash="$(sha256_of "$dir/gh-control/payload/$name")"
	printf '%s  %s\n' "$hash" "$name" >>"$dir/scripts/fixture-checksums.sha256"
}

run_fetch() {
	local dir="$1"
	shift
	(
		cd "$dir"
		export PATH="$dir/bin:$PATH"
		export GH_CONTROL_DIR="$dir/gh-control"
		export GITHUB_REPOSITORY="test/repo"
		bash scripts/fetch-sample.sh "$@"
	)
}

call_count() {
	local dir="$1" name="$2"
	wc -l <"$dir/gh-control/calls/$name" 2>/dev/null | tr -d ' ' || echo 0
}

# --- 1: fresh empty dir, all manifest files downloaded, verified, exit 0 ---
r="$tmp/repo-fresh"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
add_fixture "$r" "b.CR2" "raw-b-bytes"
LC_ALL=C sort -k2 -o "$r/scripts/fixture-checksums.sha256" "$r/scripts/fixture-checksums.sha256"
check "fresh dir fetches all" 0 run_fetch "$r"
check_contains "fresh dir reports verified" "$tmp/out" "fixtures verified: 2/2 (2 newly fetched)"
[[ -f "$r/samples/a.ARW" && -f "$r/samples/b.CR2" ]] || failures+=("fresh dir: files not present after fetch")

# --- 2: fully-present matching dir, zero gh invocations ---
r="$tmp/repo-cached"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
cp "$r/gh-control/payload/a.ARW" "$r/samples/a.ARW"
check "cached dir pure verification" 0 run_fetch "$r"
check_contains "cached dir reports zero fetched" "$tmp/out" "fixtures verified: 1/1 (0 newly fetched)"
if [[ -f "$r/gh-control/calls/a.ARW" ]]; then
	failures+=("cached dir: gh was invoked but should not have been")
fi

# --- 3: cached corrupt file, stub serves good bytes on re-fetch ---
r="$tmp/repo-selfheal"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
printf 'stale-corrupt-bytes' >"$r/samples/a.ARW"
check "corrupt cached file self-heals" 0 run_fetch "$r"
check_contains "self-heal mentions re-fetch" "$tmp/err" "re-fetching"
check_contains "self-heal confirms fetched after retry" "$tmp/out" "fetched: a.ARW (after re-fetch)"
actual="$(sha256_of "$r/samples/a.ARW")"
expected="$(sha256_of "$r/gh-control/payload/a.ARW")"
[[ "$actual" == "$expected" ]] || failures+=("self-heal: file content did not end up correct")

# --- 4: corrupt file, stub keeps serving corrupt bytes -> hard error ---
r="$tmp/repo-persistent-corrupt"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
printf 'stale-corrupt-bytes' >"$r/samples/a.ARW"
touch "$r/gh-control/corrupt/a.ARW"
check "persistent corruption hard-errors" 1 run_fetch "$r"
expected_hash="$(sha256_of "$r/gh-control/payload/a.ARW")"
printf 'corrupt-bytes-not-matching-manifest' >"$tmp/corrupt-sample"
corrupt_hash="$(sha256_of "$tmp/corrupt-sample")"
check_contains "persistent corruption names file" "$tmp/err" "a.ARW"
check_contains "persistent corruption shows expected hash" "$tmp/err" "$expected_hash"
check_contains "persistent corruption shows actual hash" "$tmp/err" "$corrupt_hash"
if [[ -f "$r/samples/a.ARW" ]]; then
	failures+=("persistent corruption: bad file was left on disk")
fi
calls="$(call_count "$r" "a.ARW")"
[[ "$calls" -le 2 ]] || failures+=("persistent corruption: gh called $calls times, expected <= 2 (one-retry bound)")

# --- 5: corrupt file, re-download itself fails -> hard error ---
r="$tmp/repo-corrupt-then-fail"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
printf 'stale-corrupt-bytes' >"$r/samples/a.ARW"
touch "$r/gh-control/fail/a.ARW"
check "corrupt then failed re-download hard-errors" 1 run_fetch "$r"
check_contains "corrupt-then-fail names file" "$tmp/err" "a.ARW"
if [[ -f "$r/samples/a.ARW" ]]; then
	failures+=("corrupt-then-fail: bad file was left on disk")
fi

# --- 6: missing file, download fails -> soft warning, exit 0 ---
r="$tmp/repo-missing-soft"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
touch "$r/gh-control/fail/a.ARW"
check "missing file with failed download is soft" 0 run_fetch "$r"
check_contains "missing file warns" "$tmp/err" "WARNING"
check_contains "missing file warning names it" "$tmp/err" "a.ARW"

# --- 7: unmanaged extra file untouched, counted in summary ---
r="$tmp/repo-unmanaged"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
cp "$r/gh-control/payload/a.ARW" "$r/samples/a.ARW"
printf 'unrelated-local-export' >"$r/samples/DSC00121-lr-contrast+25.jpg"
before_hash="$(sha256_of "$r/samples/DSC00121-lr-contrast+25.jpg")"
check "unmanaged file left alone" 0 run_fetch "$r"
after_hash="$(sha256_of "$r/samples/DSC00121-lr-contrast+25.jpg")"
[[ "$before_hash" == "$after_hash" ]] || failures+=("unmanaged file: bytes changed")
[[ -f "$r/samples/DSC00121-lr-contrast+25.jpg" ]] || failures+=("unmanaged file: was deleted")
check_contains "unmanaged file counted in summary" "$tmp/out" "unmanaged local files: 1"
check_not_contains "unmanaged file not flagged as error" "$tmp/err" "DSC00121-lr-contrast+25.jpg"

# --- 8: manifest absent -> hard error naming the manifest path ---
r="$tmp/repo-no-manifest"
new_repo "$r"
check "absent manifest hard-errors" 1 run_fetch "$r"
check_contains "absent manifest names path" "$tmp/err" "fixture-checksums.sha256"

# --- 9: manifest line with CRLF ending still verifies ---
r="$tmp/repo-crlf"
new_repo "$r"
add_fixture "$r" "a.ARW" "raw-a-bytes"
mkdir -p "$r/samples"
cp "$r/gh-control/payload/a.ARW" "$r/samples/a.ARW"
# Append a CR to every line. A temp-file redirect rather than `sed -i` (whose
# in-place flag needs a mandatory backup suffix on macOS/BSD sed — `sed -i ''` —
# so the GNU no-suffix form errors there).
sed 's/$/\r/' "$r/scripts/fixture-checksums.sha256" >"$r/scripts/fixture-checksums.sha256.tmp"
mv "$r/scripts/fixture-checksums.sha256.tmp" "$r/scripts/fixture-checksums.sha256"
check "CRLF manifest line verifies" 0 run_fetch "$r"
check_contains "CRLF manifest verified count" "$tmp/out" "fixtures verified: 1/1 (0 newly fetched)"

# --- 10: --write-manifest regenerates from release asset list ---
r="$tmp/repo-write-manifest"
new_repo "$r"
rm -f "$r/scripts/fixture-checksums.sha256"
printf 'payload-a' >"$r/gh-control/payload/a.ARW"
printf 'payload-plus' >"$r/gh-control/payload/blacks+100.png"
# The stub gh's "release view" branch cats this file; the real `gh ... --jq
# '.assets[].name'` emits one name per line, so this holds plain names, not
# the JSON --jq parses them from.
printf 'a.ARW\nblacks+100.png\n' >"$r/gh-control/asset-list.txt"
check "write-manifest regenerates" 0 run_fetch "$r" --write-manifest
manifest="$r/scripts/fixture-checksums.sha256"
[[ -f "$manifest" ]] || failures+=("write-manifest: manifest file not created")
lines="$(wc -l <"$manifest" | tr -d ' ')"
[[ "$lines" == "2" ]] || failures+=("write-manifest: expected 2 lines, got $lines")
sorted_check="$(LC_ALL=C sort -k2 "$manifest")"
[[ "$(cat "$manifest")" == "$sorted_check" ]] || failures+=("write-manifest: not sorted by filename")
check_contains "write-manifest downloaded missing asset" "$manifest" "blacks+100.png"
[[ -f "$r/samples/blacks+100.png" ]] || failures+=("write-manifest: missing asset was not downloaded")
expected_hash="$(sha256_of "$r/gh-control/payload/blacks+100.png")"
check_contains "write-manifest hash matches sha256sum format" "$manifest" "$expected_hash  blacks+100.png"

if [[ ${#failures[@]} -gt 0 ]]; then
	printf 'FAILED:\n' >&2
	printf '  - %s\n' "${failures[@]}" >&2
	exit 1
fi
printf 'all fetch-sample tests passed\n'
