#!/usr/bin/env bash
# Hermetic tests for scripts/setup.sh. Component scripts are replaced with
# local stubs inside a temp git repo so the host machine is never modified.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-setup-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_eq() {
	if [[ "$2" != "$3" ]]; then
		fail "$1: expected '$3', got '$2'"
	fi
}
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

new_repo() {
	local r="$tmp/$1"
	mkdir -p "$r/scripts/ci" "$r/stubs"
	cp "$repo_root/scripts/setup.sh" "$r/scripts/setup.sh"
	chmod +x "$r/scripts/setup.sh"

	cat >"$r/scripts/setup-sccache.sh" <<'SH'
#!/usr/bin/env bash
echo "sccache" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "sccache" ]]
SH
	cat >"$r/scripts/ci/check-hooks.sh" <<'SH'
#!/usr/bin/env bash
echo "hooks $*" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "hooks" ]]
SH
	cat >"$r/scripts/ci/bootstrap-tools.sh" <<'SH'
#!/usr/bin/env bash
echo "tools" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "tools" ]]
SH
	cat >"$r/scripts/reap-lanes-macos.sh" <<'SH'
#!/usr/bin/env bash
echo "reaper-macos $*" >>"$RPE_TEST_LOG"
echo "reaper-script=$0" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "reaper" ]]
SH
	cat >"$r/scripts/reap-lanes-linux.sh" <<'SH'
#!/usr/bin/env bash
echo "reaper-linux $*" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "reaper" ]]
SH
	cat >"$r/scripts/reap-lanes-windows.ps1" <<'PS1'
# stub
PS1
	cat >"$r/stubs/powershell" <<'SH'
#!/usr/bin/env bash
echo "reaper-windows $*" >>"$RPE_TEST_LOG"
[[ "${RPE_FAIL_COMPONENT:-}" != "reaper" ]]
SH
	chmod +x \
		"$r/scripts/setup-sccache.sh" \
		"$r/scripts/ci/check-hooks.sh" \
		"$r/scripts/ci/bootstrap-tools.sh" \
		"$r/scripts/reap-lanes-macos.sh" \
		"$r/scripts/reap-lanes-linux.sh" \
		"$r/stubs/powershell"

	git -C "$r" init -q
	git -C "$r" add -A
	git -C "$r" -c user.name=t -c user.email=t@example.invalid commit -qm init
	git -C "$r" worktree add -q "$r/.claude/worktrees/lane" -b lane 2>/dev/null
}

# 1. Default run installs all components in canonical order (Linux).
new_repo all_linux
log="$tmp/all_linux.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Linux bash "$tmp/all_linux/scripts/setup.sh" 2>&1)" || fail "all_linux: exited non-zero: $out"
expect_eq "all_linux: ran all in order" "$(cat "$log")" $'sccache\nhooks --install\ntools\nreaper-linux install'
expect_contains "all_linux: summary prints PASS" "$out" "reaper   PASS"

# 2. Positional subset runs only selected components in canonical order (deduped).
new_repo subset
log="$tmp/subset.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Linux bash "$tmp/subset/scripts/setup.sh" reaper sccache reaper 2>&1)" || fail "subset: exited non-zero: $out"
expect_eq "subset: ran sccache then reaper" "$(cat "$log")" $'sccache\nreaper-linux install'

# 3. --only and --skip combine cleanly.
new_repo only_skip
log="$tmp/only_skip.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Linux bash "$tmp/only_skip/scripts/setup.sh" --only sccache,hooks,tools --skip tools 2>&1)" || fail "only_skip: exited non-zero: $out"
expect_eq "only_skip: ran sccache and hooks" "$(cat "$log")" $'sccache\nhooks --install'

# 4. --skip alone subtracts from default all.
new_repo skip_only
log="$tmp/skip_only.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Linux bash "$tmp/skip_only/scripts/setup.sh" --skip tools,reaper 2>&1)" || fail "skip_only: exited non-zero: $out"
expect_eq "skip_only: ran sccache and hooks" "$(cat "$log")" $'sccache\nhooks --install'

# 5. macOS reaper from a linked worktree invokes main checkout's script.
new_repo mac_lane
log="$tmp/mac_lane.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Darwin bash "$tmp/mac_lane/.claude/worktrees/lane/scripts/setup.sh" reaper 2>&1)" || fail "mac_lane: exited non-zero: $out"
main_real="$(cd "$tmp/mac_lane" && pwd -P)"
expect_contains "mac_lane: invoked macos install" "$(cat "$log")" "reaper-macos install"
expect_contains "mac_lane: resolved main checkout" "$(cat "$log")" "reaper-script=$main_real/scripts/reap-lanes-macos.sh"

# 6. Windows reaper dispatches through PowerShell against main checkout.
new_repo win_lane
log="$tmp/win_lane.log"
out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=MINGW64_NT-10.0 RPE_POWERSHELL="$tmp/win_lane/stubs/powershell" bash "$tmp/win_lane/scripts/setup.sh" reaper 2>&1)" || fail "win_lane: exited non-zero: $out"
expect_contains "win_lane: invoked powershell install" "$(cat "$log")" "reaper-windows -NoProfile -ExecutionPolicy Bypass -File"
expect_contains "win_lane: targets reap-lanes-windows.ps1" "$(cat "$log")" "reap-lanes-windows.ps1 install"

# 7. A failing component does not prevent remaining components from running and exits 1.
new_repo partial_fail
log="$tmp/partial_fail.log"
if out="$(RPE_TEST_LOG="$log" RPE_SETUP_OS=Linux RPE_FAIL_COMPONENT=tools bash "$tmp/partial_fail/scripts/setup.sh" 2>&1)"; then
	fail "partial_fail: expected non-zero exit"
fi
expect_eq "partial_fail: ran every component" "$(cat "$log")" $'sccache\nhooks --install\ntools\nreaper-linux install'
expect_contains "partial_fail: marks tools FAIL" "$out" "tools    FAIL"
expect_contains "partial_fail: marks reaper PASS" "$out" "reaper   PASS"

# 8. --list and --help exit 0 without running anything.
new_repo meta
log="$tmp/meta.log"
out="$(RPE_TEST_LOG="$log" bash "$tmp/meta/scripts/setup.sh" --list 2>&1)" || fail "--list failed"
expect_contains "--list mentions sccache" "$out" "sccache"
expect_contains "--list mentions reaper" "$out" "reaper"
[[ ! -e "$log" ]] || fail "--list should not run components"

# 9. Invalid component or empty selection exits 2.
set +e
bash "$tmp/meta/scripts/setup.sh" bogus >/dev/null 2>&1
rc=$?
set -e
expect_eq "unknown component exits 2" "$rc" "2"

set +e
bash "$tmp/meta/scripts/setup.sh" --only hooks --skip hooks >/dev/null 2>&1
rc=$?
set -e
expect_eq "empty selection exits 2" "$rc" "2"

if ((failures)); then
	printf '%d test(s) failed\n' "$failures" >&2
	exit 1
fi
echo "all setup tests passed"
