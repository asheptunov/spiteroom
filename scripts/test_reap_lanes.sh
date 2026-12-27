#!/usr/bin/env bash
# Hermetic black-box tests for the RPE lane reaper and scheduler wrappers.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
core="$repo_root/scripts/reap-lanes.sh"
manager="$repo_root/scripts/reap-lanes-macos.sh"
real_git="$(command -v git)"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-reaper-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_status() { [[ "$LAST_STATUS" -eq "$2" ]] || fail "$1: expected status $2, got $LAST_STATUS ($LAST_OUTPUT)"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }
expect_exists() { [[ -e "$2" || -L "$2" ]] || fail "$1: expected to exist: $2"; }
expect_absent() { [[ ! -e "$2" && ! -L "$2" ]] || fail "$1: expected absent: $2"; }
expect_file_empty() { [[ ! -s "$2" ]] || fail "$1: expected empty file $2: $(cat "$2")"; }
make_dir_link() {
  local target="$1" link="$2"
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
      RPE_TEST_LINK_TARGET="$(cygpath -aw "$target")" \
      RPE_TEST_LINK_PATH="$(cygpath -aw "$link")" \
        powershell.exe -NoProfile -NonInteractive -Command \
        '$ErrorActionPreference="Stop"; New-Item -ItemType Junction -Path $env:RPE_TEST_LINK_PATH -Target $env:RPE_TEST_LINK_TARGET | Out-Null'
      ;;
    *)
      ln -s "$target" "$link"
      ;;
  esac
}

make_fakes() {
  cat >"$T_BIN/git" <<'SH'
#!/usr/bin/env bash
case " $* " in
  *" fetch --prune origin "*)
    printf 'FETCH\n' >>"$RPE_TEST_FETCH_LOG"
    [[ "${RPE_TEST_FETCH_SLEEP:-0}" == "0" ]] || sleep "$RPE_TEST_FETCH_SLEEP"
    exit "${RPE_TEST_FETCH_STATUS:-0}"
    ;;
  *" worktree list --porcelain "*)
    [[ "${RPE_TEST_ENUM_STATUS:-0}" == "0" ]] || exit "$RPE_TEST_ENUM_STATUS"
    ;;
  *" worktree remove --force "*)
    target="${!#}"
    printf 'REMOVE\t%s\n' "$target" >>"$RPE_TEST_ACTION_LOG"
    case "$target" in *"${RPE_TEST_REMOVE_FAIL_MATCH:-__never__}"*) exit 1 ;; esac
    ;;
  *" worktree prune "*) printf 'PRUNE\n' >>"$RPE_TEST_ACTION_LOG" ;;
  *" branch -D "*) printf 'BRANCH\t%s\n' "${!#}" >>"$RPE_TEST_ACTION_LOG" ;;
esac
exec "$RPE_TEST_REAL_GIT" "$@"
SH
  cat >"$T_BIN/gh" <<'SH'
#!/usr/bin/env bash
[[ "${RPE_TEST_GH_STATUS:-0}" == "0" ]] || exit "$RPE_TEST_GH_STATUS"
cat "$RPE_TEST_PR_DATA"
SH
  cat >"$T_BIN/launchctl" <<'SH'
#!/usr/bin/env bash
command_name="${1:-}"
printf '%s\t%s\n' "$command_name" "$*" >>"$RPE_TEST_LAUNCH_LOG"
case "$command_name" in
  bootstrap)
    plist="${!#}"
	case "$plist" in
	  *.probe.*)
		cp "$plist" "${RPE_TEST_CAPTURE_PLIST:-$plist.capture}" 2>/dev/null || true
		case "${RPE_TEST_PROBE_BEHAVIOR:-success}" in
		  success) printf '0\n' >"$RPE_LOG_DIR/probe-$RPE_PROBE_ID.result" ;;
		  failure) printf '7\n' >"$RPE_LOG_DIR/probe-$RPE_PROBE_ID.result" ;;
		  timeout) ;;
		  bootstrap-fail) exit 1 ;;
		esac
		;;
      *) : >"$RPE_TEST_LOADED" ;;
    esac
    ;;
  bootout)
    case "${2:-}" in *.probe.*) ;; *) rm -f "$RPE_TEST_LOADED" ;; esac
    ;;
  print)
    [[ -f "$RPE_TEST_LOADED" ]] || exit 1
    printf 'label = com.asheptunov.rpe-lane-cleanup\nstate = waiting\n'
    ;;
esac
SH
  chmod +x "$T_BIN/git" "$T_BIN/gh" "$T_BIN/launchctl"
}

# Build one template fixture git repo once and copy it for each scenario so
# Windows Git Bash avoids spawning ~10 git.exe processes per fixture (~160 spawns).
TEMPLATE_REPO=""
ensure_template_repo() {
  [[ -n "$TEMPLATE_REPO" && -d "$TEMPLATE_REPO" ]] && return 0
  TEMPLATE_REPO="$tmp/_template_repo"
  mkdir -p "$TEMPLATE_REPO/scripts"
  "$real_git" -C "$TEMPLATE_REPO" init -q
  "$real_git" -C "$TEMPLATE_REPO" checkout -q -b main
  "$real_git" -C "$TEMPLATE_REPO" config user.email reaper-test@example.invalid
  "$real_git" -C "$TEMPLATE_REPO" config user.name 'Reaper Test'
  "$real_git" -C "$TEMPLATE_REPO" config core.autocrlf false
  printf '# Agent Guidance\n' >"$TEMPLATE_REPO/AGENTS.md"
  printf 'fixture\n' >"$TEMPLATE_REPO/README.md"
  printf '/.cargo/\n' >"$TEMPLATE_REPO/.gitignore"
  cp "$core" "$TEMPLATE_REPO/scripts/reap-lanes.sh"
  cp "$manager" "$TEMPLATE_REPO/scripts/reap-lanes-macos.sh"
  chmod +x "$TEMPLATE_REPO/scripts/reap-lanes.sh" "$TEMPLATE_REPO/scripts/reap-lanes-macos.sh"
  "$real_git" -C "$TEMPLATE_REPO" add .gitignore AGENTS.md README.md scripts
  "$real_git" -C "$TEMPLATE_REPO" -c core.hooksPath="$TEMPLATE_REPO/.git/no-hooks" commit -q -m initial
  "$real_git" -C "$TEMPLATE_REPO" remote add origin git@github.com:asheptunov/spiteroom.git
}

new_fixture() {
  local name="$1" custom_repo="${2:-}"
  ensure_template_repo
  T_ROOT="$tmp/$name"
  T_HOME="$T_ROOT/home"
  T_REPO="${custom_repo:-$T_ROOT/repo}"
  T_CACHE="$T_ROOT/cache"
  T_LOG="$T_ROOT/log"
  T_BIN="$T_ROOT/bin"
  T_ACTION="$T_ROOT/actions.log"
  T_FETCH="$T_ROOT/fetch.log"
  T_PR="$T_ROOT/pr.tsv"
  T_LAUNCH="$T_ROOT/launch.log"
  T_LOADED="$T_ROOT/loaded"
  mkdir -p "$T_HOME" "$(dirname "$T_REPO")" "$T_CACHE" "$T_LOG" "$T_BIN"
  : >"$T_ACTION"; : >"$T_FETCH"; : >"$T_PR"; : >"$T_LAUNCH"
  cp -R "$TEMPLATE_REPO" "$T_REPO"
  # This checkout sets core.hooksPath to an absolute path, which a fixture repo
  # would otherwise inherit -- the commit-msg hook then rejects the fixture's
  # own commits and every reaper test fails. Point hooksPath at an empty path
  # inside this copy.
  printf '\thooksPath = %s/.git/no-hooks\n' "$T_REPO" >>"$T_REPO/.git/config"
  make_fakes
}

add_worktree() {
  local path="$1" branch="$2" mode="${3:-upstream}"
  mkdir -p "$(dirname "$path")"
  if [[ "$mode" == "detached" ]]; then
    "$real_git" -C "$T_REPO" worktree add -q --detach "$path" main
    WT_HEAD="$($real_git -C "$path" rev-parse HEAD)"
    return
  fi
  "$real_git" -C "$T_REPO" worktree add -q -b "$branch" "$path" main
  WT_HEAD="$($real_git -C "$path" rev-parse HEAD)"
  if [[ "$mode" == "upstream" ]]; then
    "$real_git" -C "$T_REPO" update-ref "refs/remotes/origin/$branch" "$WT_HEAD"
    "$real_git" -C "$T_REPO" branch --set-upstream-to="origin/$branch" "$branch" >/dev/null
  fi
}

add_pr() { printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" >>"$T_PR"; }

run_reaper() {
  set +e
  LAST_OUTPUT="$(HOME="$T_HOME" RPE_REPO="$T_REPO" RPE_CACHE_DIR="$T_CACHE" RPE_LOG_DIR="$T_LOG" \
    RPE_TEST_REAL_GIT="$real_git" RPE_TEST_ACTION_LOG="$T_ACTION" RPE_TEST_FETCH_LOG="$T_FETCH" \
    RPE_TEST_PR_DATA="$T_PR" PATH="$T_BIN:$PATH" \
    RPE_TEST_FETCH_STATUS="${TEST_FETCH_STATUS:-0}" RPE_TEST_FETCH_SLEEP="${TEST_FETCH_SLEEP:-0}" \
    RPE_TEST_ENUM_STATUS="${TEST_ENUM_STATUS:-0}" RPE_TEST_GH_STATUS="${TEST_GH_STATUS:-0}" \
    RPE_TEST_REMOVE_FAIL_MATCH="${TEST_REMOVE_FAIL_MATCH:-__never__}" \
    /bin/bash "$core" "$@" 2>&1)"
  LAST_STATUS=$?
  set -e
}

run_manager() {
  local command_name="$1"
  set +e
  LAST_OUTPUT="$(HOME="$T_HOME" RPE_REPO="$T_REPO" RPE_LOG_DIR="$T_LOG" \
    RPE_LAUNCHCTL="$T_BIN/launchctl" RPE_PROBE_ID="${TEST_PROBE_ID:-probe}" \
    RPE_PROBE_TIMEOUT="${TEST_PROBE_TIMEOUT:-2}" RPE_TEST_PROBE_BEHAVIOR="${TEST_PROBE_BEHAVIOR:-success}" \
    RPE_TEST_LAUNCH_LOG="$T_LAUNCH" RPE_TEST_LOADED="$T_LOADED" \
    RPE_TEST_CAPTURE_PLIST="${TEST_CAPTURE_PLIST:-$T_ROOT/captured.plist}" \
    RPE_TEST_REAL_GIT="$real_git" RPE_TEST_ACTION_LOG="$T_ACTION" RPE_TEST_FETCH_LOG="$T_FETCH" \
    RPE_TEST_PR_DATA="$T_PR" PATH="$T_BIN:$PATH" \
    /bin/bash "$manager" "$command_name" 2>&1)"
  LAST_STATUS=$?
  set -e
}

printf 'reaper: CLI and dry-run safety\n'
set +e
LAST_OUTPUT="$(/bin/bash "$core" --bogus 2>&1)"; LAST_STATUS=$?
set -e
expect_status "unknown argument" 2
set +e
LAST_OUTPUT="$(/bin/bash "$core" --dry-run extra 2>&1)"; LAST_STATUS=$?
set -e
expect_status "multiple arguments" 2

new_fixture dry-run
"$real_git" -C "$T_REPO" remote set-url origin https://github.com/asheptunov/spiteroom.git
add_worktree "$T_ROOT/worktrees/lane with spaces" feature/dry upstream
add_pr 1 MERGED feature/dry "$WT_HEAD"
mkdir -p "$T_CACHE/rpe-target-lane with spaces" "$T_CACHE/rpe-target-orphan"
refs_before="$($real_git -C "$T_REPO" show-ref)"
worktrees_before="$($real_git -C "$T_REPO" worktree list --porcelain)"
run_reaper --dry-run
expect_status "dry-run succeeds" 0
expect_file_empty "dry-run skips fetch" "$T_FETCH"
expect_file_empty "dry-run has no destructive Git actions" "$T_ACTION"
expect_exists "dry-run keeps worktree" "$T_ROOT/worktrees/lane with spaces"
expect_exists "dry-run keeps owner cache" "$T_CACHE/rpe-target-lane with spaces"
expect_exists "dry-run keeps orphan cache" "$T_CACHE/rpe-target-orphan"
[[ "$refs_before" == "$($real_git -C "$T_REPO" show-ref)" ]] || fail "dry-run changed refs"
[[ "$worktrees_before" == "$($real_git -C "$T_REPO" worktree list --porcelain)" ]] || fail "dry-run changed worktree registrations"

printf 'reaper: prerequisite failures fail closed\n'
new_fixture wrong-repo
"$real_git" -C "$T_REPO" remote set-url origin https://github.com/example/not-rpe.git
run_reaper
expect_status "wrong repository rejected" 1
expect_file_empty "wrong repository has no destructive actions" "$T_ACTION"

for scenario in fetch enum github; do
  new_fixture "fail-$scenario"
  add_worktree "$T_ROOT/worktrees/doomed" "feature/$scenario" upstream
  add_pr 2 MERGED "feature/$scenario" "$WT_HEAD"
  mkdir -p "$T_CACHE/rpe-target-doomed"
  TEST_FETCH_STATUS=0; TEST_ENUM_STATUS=0; TEST_GH_STATUS=0
  case "$scenario" in fetch) TEST_FETCH_STATUS=1 ;; enum) TEST_ENUM_STATUS=1 ;; github) TEST_GH_STATUS=1 ;; esac
  run_reaper
  expect_status "$scenario failure is nonzero" 1
  expect_file_empty "$scenario failure has zero delete/prune commands" "$T_ACTION"
  expect_exists "$scenario failure keeps worktree" "$T_ROOT/worktrees/doomed"
  unset TEST_FETCH_STATUS TEST_ENUM_STATUS TEST_GH_STATUS
done

new_fixture invalid-provider
add_worktree "$T_ROOT/worktrees/doomed" feature/invalid upstream
printf 'not-a-number\tMERGED\tfeature/invalid\tdeadbeef\n' >"$T_PR"
run_reaper
expect_status "invalid provider output" 1
expect_file_empty "invalid provider output has zero delete/prune commands" "$T_ACTION"

printf 'reaper: conservative worktree decisions and PR identity\n'
new_fixture keep-rules
add_worktree "$T_ROOT/wt/open" feature/open upstream; add_pr 10 OPEN feature/open "$WT_HEAD"
add_worktree "$T_ROOT/wt/no-pr" feature/no-pr upstream
add_worktree "$T_ROOT/wt/dirty" feature/dirty upstream; add_pr 11 MERGED feature/dirty "$WT_HEAD"; printf 'dirty\n' >>"$T_ROOT/wt/dirty/README.md"
add_worktree "$T_ROOT/wt/untracked" feature/untracked upstream; add_pr 12 CLOSED feature/untracked "$WT_HEAD"; printf 'new\n' >"$T_ROOT/wt/untracked/new.txt"
add_worktree "$T_ROOT/wt/ahead" feature/ahead upstream; ahead_upstream="$WT_HEAD"; printf 'ahead\n' >>"$T_ROOT/wt/ahead/README.md"; "$real_git" -C "$T_ROOT/wt/ahead" add README.md; "$real_git" -C "$T_ROOT/wt/ahead" commit -q -m ahead; add_pr 13 MERGED feature/ahead "$ahead_upstream"
add_worktree "$T_ROOT/wt/detached" ignored detached
add_worktree "$T_ROOT/wt/old-pr" feature/old-pr upstream; add_pr 14 MERGED feature/old-pr 0000000000000000000000000000000000000000
add_worktree "$T_ROOT/wt/reused" feature/reused upstream; reused_head="$WT_HEAD"; add_pr 15 MERGED feature/reused "$reused_head"; add_pr 16 OPEN feature/reused 1111111111111111111111111111111111111111
run_reaper
expect_status "keep-rule pass" 0
for path in open no-pr dirty untracked ahead detached old-pr reused; do expect_exists "keep $path" "$T_ROOT/wt/$path"; done
expect_contains "open veto logged" "$LAST_OUTPUT" "OPEN PR with the same branch name"
expect_contains "primary protected" "$LAST_OUTPUT" "is primary checkout"

printf 'reaper: merged/closed proof and external paths\n'
new_fixture removal-rules
add_worktree "$T_ROOT/wt/merged" feature/merged upstream; add_pr 20 MERGED feature/merged "$WT_HEAD"
add_worktree "$T_ROOT/wt/closed" feature/closed upstream; add_pr 21 CLOSED feature/closed "$WT_HEAD"
add_worktree "$T_ROOT/wt/no-upstream" feature/no-upstream none; add_pr 22 MERGED feature/no-upstream "$WT_HEAD"
add_worktree "$T_ROOT/wt/drifted" feature/drifted none; add_pr 23 MERGED feature/drifted 2222222222222222222222222222222222222222
add_worktree "$T_ROOT/external lanes/path with spaces" feature/external upstream; add_pr 24 MERGED feature/external "$WT_HEAD"
add_worktree "$T_ROOT/wt/behind" feature/behind upstream
behind_local="$WT_HEAD"
tree="$($real_git -C "$T_REPO" rev-parse "$behind_local^{tree}")"
behind_remote="$(printf 'remote head\n' | $real_git -C "$T_REPO" commit-tree "$tree" -p "$behind_local")"
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/feature/behind "$behind_remote"
add_pr 25 MERGED feature/behind "$behind_remote"
# Upstream configured but its remote-tracking ref deleted (origin branch removed
# after the PR merged): exact-HEAD MERGED proof must still reap; no proof keeps.
add_worktree "$T_ROOT/wt/deleted-upstream" feature/deleted-upstream upstream; add_pr 26 MERGED feature/deleted-upstream "$WT_HEAD"
"$real_git" -C "$T_REPO" update-ref -d refs/remotes/origin/feature/deleted-upstream
add_worktree "$T_ROOT/wt/deleted-upstream-no-pr" feature/deleted-upstream-no-pr upstream
"$real_git" -C "$T_REPO" update-ref -d refs/remotes/origin/feature/deleted-upstream-no-pr
run_reaper
expect_status "removal-rule pass" 0
for path in "$T_ROOT/wt/merged" "$T_ROOT/wt/closed" "$T_ROOT/wt/no-upstream" "$T_ROOT/external lanes/path with spaces" "$T_ROOT/wt/behind" "$T_ROOT/wt/deleted-upstream"; do expect_absent "eligible worktree removed" "$path"; done
expect_exists "drifted worktree stays" "$T_ROOT/wt/drifted"
expect_exists "deleted upstream without PR proof stays" "$T_ROOT/wt/deleted-upstream-no-pr"
expect_contains "deleted-upstream veto logged" "$LAST_OUTPUT" "upstream deleted and no terminal PR"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feature/closed || fail "CLOSED worktree branch must remain"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feature/drifted || fail "drifted branch must remain"

printf 'reaper: global cache claims and path validation\n'
new_fixture cache-rules
add_worktree "$T_ROOT/wt/configured" feature/configured upstream; configured_head="$WT_HEAD"; add_pr 30 MERGED feature/configured "$configured_head"
mkdir -p "$T_ROOT/wt/configured/.cargo" "$T_CACHE/rpe-target-configured-explicit"
printf '[build]\ntarget-dir = "%s"\n' "$T_CACHE/rpe-target-configured-explicit" >"$T_ROOT/wt/configured/.cargo/config.toml"

add_worktree "$T_ROOT/wt/outside" feature/outside upstream; add_pr 31 MERGED feature/outside "$WT_HEAD"
mkdir -p "$T_ROOT/wt/outside/.cargo" "$T_ROOT/outside/rpe-target-outside" "$T_CACHE/rpe-target-outside"
printf '[build]\ntarget-dir = "%s"\n' "$T_ROOT/outside/rpe-target-outside" >"$T_ROOT/wt/outside/.cargo/config.toml"

add_worktree "$T_ROOT/wt/symlink-config" feature/symlink-config upstream; add_pr 32 MERGED feature/symlink-config "$WT_HEAD"
mkdir -p "$T_ROOT/wt/symlink-config/.cargo" "$T_ROOT/symlink-destination" "$T_CACHE/rpe-target-symlink-config"
make_dir_link "$T_ROOT/symlink-destination" "$T_CACHE/rpe-target-linked"
printf '[build]\ntarget-dir = "%s"\n' "$T_CACHE/rpe-target-linked" >"$T_ROOT/wt/symlink-config/.cargo/config.toml"

add_worktree "$T_ROOT/a/same" feature/same-reap upstream; add_pr 33 MERGED feature/same-reap "$WT_HEAD"
add_worktree "$T_ROOT/b/same" feature/same-keep upstream; add_pr 34 OPEN feature/same-keep "$WT_HEAD"
mkdir -p "$T_CACHE/rpe-target-same"

add_worktree "$T_ROOT/wt/shared-reap" feature/shared-reap upstream; add_pr 35 MERGED feature/shared-reap "$WT_HEAD"
add_worktree "$T_ROOT/wt/shared-keep" feature/shared-keep upstream; add_pr 36 OPEN feature/shared-keep "$WT_HEAD"
mkdir -p "$T_ROOT/wt/shared-reap/.cargo" "$T_ROOT/wt/shared-keep/.cargo" "$T_CACHE/rpe-target-shared"
printf '[build]\ntarget-dir = "%s"\n' "$T_CACHE/rpe-target-shared" >"$T_ROOT/wt/shared-reap/.cargo/config.toml"
printf '[build]\ntarget-dir = "%s"\n' "$T_CACHE/rpe-target-shared" >"$T_ROOT/wt/shared-keep/.cargo/config.toml"
mkdir -p "$T_CACHE/rpe-target-orphan"
make_dir_link "$T_ROOT/symlink-destination" "$T_CACHE/rpe-target-orphan-link"
run_reaper
expect_status "cache-rule pass" 0
expect_absent "explicit configured cache removed" "$T_CACHE/rpe-target-configured-explicit"
expect_exists "outside-root configured cache untouched" "$T_ROOT/outside/rpe-target-outside"
expect_absent "outside config uses and removes only fallback" "$T_CACHE/rpe-target-outside"
expect_exists "configured symlink rejected" "$T_CACHE/rpe-target-linked"
expect_absent "symlink config fallback removed" "$T_CACHE/rpe-target-symlink-config"
expect_exists "same-basename collision keeps cache" "$T_CACHE/rpe-target-same"
expect_exists "shared-target claim keeps cache" "$T_CACHE/rpe-target-shared"
expect_absent "true orphan removed" "$T_CACHE/rpe-target-orphan"
expect_exists "orphan symlink rejected" "$T_CACHE/rpe-target-orphan-link"

printf 'reaper: removal failures retain every dependent resource\n'
new_fixture removal-failure
add_worktree "$T_ROOT/wt/fail-me" feature/fail-me upstream; failed_head="$WT_HEAD"; add_pr 40 MERGED feature/fail-me "$failed_head"
mkdir -p "$T_CACHE/rpe-target-fail-me"
TEST_REMOVE_FAIL_MATCH="fail-me"
run_reaper
unset TEST_REMOVE_FAIL_MATCH
expect_status "worktree removal failure is nonzero" 1
expect_exists "failed removal keeps directory" "$T_ROOT/wt/fail-me"
expect_exists "failed removal keeps cache" "$T_CACHE/rpe-target-fail-me"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feature/fail-me || fail "failed removal must keep branch"
case "$(cat "$T_ACTION")" in *$'BRANCH\tfeature/fail-me'*) fail "failed removal attempted branch deletion" ;; esac

printf 'reaper: exact merged branch deletion proof\n'
new_fixture branch-rules
main_head="$($real_git -C "$T_REPO" rev-parse main)"
"$real_git" -C "$T_REPO" branch feature/delete "$main_head"; add_pr 50 MERGED feature/delete "$main_head"
"$real_git" -C "$T_REPO" branch feature/closed-branch "$main_head"; add_pr 51 CLOSED feature/closed-branch "$main_head"
"$real_git" -C "$T_REPO" branch feature/old-merged "$main_head"; add_pr 52 MERGED feature/old-merged 3333333333333333333333333333333333333333
tree="$($real_git -C "$T_REPO" rev-parse "$main_head^{tree}")"
diverged="$(printf 'diverged\n' | $real_git -C "$T_REPO" commit-tree "$tree" -p "$main_head")"
"$real_git" -C "$T_REPO" update-ref refs/heads/feature/diverged "$diverged"; add_pr 53 MERGED feature/diverged "$diverged"
add_worktree "$T_ROOT/wt/checked" feature/checked upstream; add_pr 54 OPEN feature/checked "$WT_HEAD"
run_reaper
expect_status "branch-rule pass" 0
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feature/delete && fail "exact merged ancestor branch should be deleted"
for branch in closed-branch old-merged diverged checked; do "$real_git" -C "$T_REPO" show-ref --verify --quiet "refs/heads/feature/$branch" || fail "branch should stay: $branch"; done
expect_contains "restore SHA logged" "$LAST_OUTPUT" "restore: git branch feature/delete $main_head"

printf 'reaper: concurrent lock collision\n'
new_fixture lock-collision
TEST_FETCH_SLEEP=2; TEST_GH_STATUS=1
run_reaper >"$T_ROOT/first.runner" 2>&1 & first_pid=$!
for ignored in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
  compgen -G "$T_LOG/lock-*.d" >/dev/null && break
  sleep 0.1
done
TEST_FETCH_SLEEP=0; TEST_GH_STATUS=0
run_reaper
expect_status "lock collision exits successfully" 0
expect_contains "lock collision reported" "$LAST_OUTPUT" "already running"
wait "$first_pid" || true
unset TEST_FETCH_SLEEP TEST_GH_STATUS
expect_file_empty "colliding run performs no delete/prune actions" "$T_ACTION"

printf 'reaper: macOS LaunchAgent lifecycle\n'
new_fixture mac-lifecycle "$tmp/mac-lifecycle/repo & canonical"
TEST_PROBE_ID=success; TEST_PROBE_BEHAVIOR=success; TEST_CAPTURE_PLIST="$T_ROOT/probe-captured.plist"
run_manager install
expect_status "macOS install" 0
expect_contains "probe success reported" "$LAST_OUTPUT" "launchd-context dry-run probe succeeded"
plist="$T_HOME/Library/LaunchAgents/com.asheptunov.rpe-lane-cleanup.plist"
expect_exists "real plist installed" "$plist"
expect_contains "plist escapes repository" "$(cat "$plist")" "repo &amp; canonical"
expect_contains "plist uses explicit bash" "$(cat "$plist")" "<string>/bin/bash</string>"
expect_contains "plist schedules minute 47" "$(cat "$plist")" "<integer>47</integer>"
expect_contains "probe is RunAtLoad" "$(cat "$T_ROOT/probe-captured.plist")" "<key>RunAtLoad</key><true/>"
expect_contains "probe invokes dry-run" "$(cat "$T_ROOT/probe-captured.plist")" "--dry-run"
if command -v plutil >/dev/null 2>&1; then
  plutil -lint "$plist" >/dev/null 2>&1 || fail "installed plist is not valid XML"
  plutil -lint "$T_ROOT/probe-captured.plist" >/dev/null 2>&1 || fail "probe plist is not valid XML"
fi
expect_absent "probe plist cleaned" "$T_HOME/Library/LaunchAgents/com.asheptunov.rpe-lane-cleanup.probe.success.plist"
expect_absent "probe result cleaned" "$T_LOG/probe-success.result"
run_manager install
expect_status "macOS reinstall is idempotent" 0
run_manager status
expect_status "macOS status" 0
expect_contains "status prints launchctl state" "$LAST_OUTPUT" "state = waiting"
run_manager uninstall
expect_status "macOS uninstall" 0
expect_absent "uninstall removes owned plist" "$plist"
mkdir -p "$T_LOG"; printf 'preserve\n' >"$T_LOG/reap-history.log"
run_manager uninstall
expect_status "macOS repeated uninstall" 0
expect_exists "uninstall preserves run logs" "$T_LOG/reap-history.log"
run_manager status
expect_status "status reports uninstalled" 1

for behavior in failure timeout; do
  new_fixture "mac-$behavior"
  TEST_PROBE_ID="$behavior"; TEST_PROBE_BEHAVIOR="$behavior"; TEST_PROBE_TIMEOUT=1
  if [[ "$behavior" == "timeout" ]]; then printf '0\n' >"$T_LOG/probe-$behavior.result"; fi
  run_manager install
  expect_status "probe $behavior blocks install" 1
  expect_absent "probe $behavior leaves no real plist" "$T_HOME/Library/LaunchAgents/com.asheptunov.rpe-lane-cleanup.plist"
  expect_absent "probe $behavior plist cleaned" "$T_HOME/Library/LaunchAgents/com.asheptunov.rpe-lane-cleanup.probe.$behavior.plist"
  expect_absent "probe $behavior result cleaned" "$T_LOG/probe-$behavior.result"
  unset TEST_PROBE_TIMEOUT
done

new_fixture mac-bootstrap-fail
TEST_PROBE_ID=bootstrap; TEST_PROBE_BEHAVIOR=bootstrap-fail
run_manager install
expect_status "probe bootstrap failure blocks install" 1
expect_absent "bootstrap failure cleans probe plist" "$T_HOME/Library/LaunchAgents/com.asheptunov.rpe-lane-cleanup.probe.bootstrap.plist"

protected_root="$tmp/mac-protected/home"
new_fixture mac-protected "$protected_root/Documents/spiteroom"
T_HOME="$protected_root"
unset TEST_PROBE_ID TEST_PROBE_BEHAVIOR
run_manager install
expect_status "protected path refused" 1
expect_contains "protected path explains TCC remedy" "$LAST_OUTPUT" "do not grant Full Disk Access"
expect_file_empty "protected path never calls launchctl" "$T_LAUNCH"

printf 'reaper: Windows scheduler stays checkout-relative and hidden\n'
wrapper="$(cat "$repo_root/scripts/reap-lanes-cron.cmd")"
manager="$(cat "$repo_root/scripts/reap-lanes-windows.ps1")"
expect_contains "Windows compatibility wrapper derives scripts directory" "$wrapper" "%~dp0"
expect_contains "Windows compatibility wrapper delegates to manager" "$wrapper" "reap-lanes-windows.ps1"
expect_contains "Windows manager derives repository" "$manager" '$PSScriptRoot'
expect_contains "Windows manager invokes explicit Git Bash" "$manager" "Git\usr\bin\bash.exe"
expect_contains "Windows manager owns Task Scheduler action" "$manager" "New-ScheduledTaskAction"
expect_contains "Windows manager uses GUI pythonw launcher" "$manager" "reap-lanes-hidden.pyw"
expect_contains "Windows manager keeps hidden PowerShell fallback" "$manager" "-WindowStyle Hidden"
hidden_pyw="$(cat "$repo_root/scripts/reap-lanes-hidden.pyw")"
expect_contains "Windows hidden launcher sets CREATE_NO_WINDOW" "$hidden_pyw" "CREATE_NO_WINDOW"
expect_contains "Windows manager schedules hourly runs" "$manager" "RepetitionInterval"
case "$wrapper" in *"/Users/"*|*"/c/Users/andri"*|*"Documents/RawPhotoEditor"*) fail "Windows wrapper contains a machine-specific checkout path" ;; esac
case "$manager" in *"/Users/"*|*"/c/Users/andri"*|*"Documents/RawPhotoEditor"*) fail "Windows manager contains a machine-specific checkout path" ;; esac

printf 'reaper: origin/main auto-tracking and direct/cherry-pick landings\n'
new_fixture origin-main-landings
base_head="$($real_git -C "$T_REPO" rev-parse main)"
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/main "$base_head"

# 1. Worktree created from origin/main (auto-tracks refs/remotes/origin/main),
#    commits work, and pushes directly to origin/main (no PR, local main stale).
"$real_git" -C "$T_REPO" worktree add -q -b feat/direct-push "$T_ROOT/wt/direct-push" origin/main
printf 'direct\n' >"$T_ROOT/wt/direct-push/direct.txt"
"$real_git" -C "$T_ROOT/wt/direct-push" add direct.txt
"$real_git" -C "$T_ROOT/wt/direct-push" commit -q -m "feat: direct push"
direct_head="$($real_git -C "$T_ROOT/wt/direct-push" rev-parse HEAD)"
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/main "$direct_head"

# 2. Worktree created from origin/main whose commit is cherry-picked onto
#    origin/main (different commit SHA, same patch-id).
"$real_git" -C "$T_REPO" worktree add -q -b feat/cherry-landed "$T_ROOT/wt/cherry-landed" "$base_head"
"$real_git" -C "$T_REPO" branch --set-upstream-to=origin/main feat/cherry-landed >/dev/null
printf 'cherry\n' >"$T_ROOT/wt/cherry-landed/cherry.txt"
"$real_git" -C "$T_ROOT/wt/cherry-landed" add cherry.txt
"$real_git" -C "$T_ROOT/wt/cherry-landed" commit -q -m "feat: cherry landed"
cherry_head="$($real_git -C "$T_ROOT/wt/cherry-landed" rev-parse HEAD)"
# Apply the same patch on top of current origin/main in a throwaway detached tree
"$real_git" -C "$T_REPO" worktree add -q --detach "$T_ROOT/wt/cherry-apply" "$direct_head"
"$real_git" -C "$T_ROOT/wt/cherry-apply" cherry-pick "$cherry_head" >/dev/null 2>&1
new_origin_main="$($real_git -C "$T_ROOT/wt/cherry-apply" rev-parse HEAD)"
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/main "$new_origin_main"
"$real_git" -C "$T_REPO" worktree remove --force "$T_ROOT/wt/cherry-apply"

# 3. Brand-new clean worktree branched from origin/main with zero commits (< grace): MUST KEEP.
"$real_git" -C "$T_REPO" worktree add -q -b feat/fresh-empty "$T_ROOT/wt/fresh-empty" origin/main

# 4. Worktree with unpushed local commit NOT on origin/main: MUST KEEP.
"$real_git" -C "$T_REPO" worktree add -q -b feat/unpushed "$T_ROOT/wt/unpushed" origin/main
printf 'wip\n' >"$T_ROOT/wt/unpushed/wip.txt"
"$real_git" -C "$T_ROOT/wt/unpushed" add wip.txt
"$real_git" -C "$T_ROOT/wt/unpushed" commit -q -m "wip: unpushed"

# 5. Worktree tracking a different feature branch upstream: MUST KEEP.
"$real_git" -C "$T_REPO" worktree add -q -b feat/foreign-up "$T_ROOT/wt/foreign-up" origin/main
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/feat/other "$new_origin_main"
"$real_git" -C "$T_REPO" branch --set-upstream-to=origin/feat/other feat/foreign-up >/dev/null

run_reaper
expect_status "origin/main landings pass" 0
expect_absent "direct-push worktree removed" "$T_ROOT/wt/direct-push"
expect_absent "cherry-landed worktree removed" "$T_ROOT/wt/cherry-landed"
expect_exists "fresh empty worktree kept" "$T_ROOT/wt/fresh-empty"
expect_exists "unpushed worktree kept" "$T_ROOT/wt/unpushed"
expect_exists "foreign-upstream worktree kept" "$T_ROOT/wt/foreign-up"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feat/direct-push && fail "direct-push branch should be deleted even when local main is stale"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feat/cherry-landed && fail "cherry-landed branch should be deleted"
"$real_git" -C "$T_REPO" show-ref --verify --quiet refs/heads/feat/unpushed || fail "unpushed branch must remain"
expect_contains "foreign upstream veto logged" "$LAST_OUTPUT" "upstream does not match the fetched origin branch"

printf 'reaper: detached HEAD ancestor and grace period\n'
new_fixture detached-rules
base_head="$($real_git -C "$T_REPO" rev-parse main)"
"$real_git" -C "$T_REPO" update-ref refs/remotes/origin/main "$base_head"

# 1. Clean detached ancestor older than grace -> REAP
"$real_git" -C "$T_REPO" worktree add -q --detach "$T_ROOT/wt/det-old" "$base_head"
touch -d "2 days ago" "$T_ROOT/wt/det-old/.git" 2>/dev/null || touch -t 202001010000 "$T_ROOT/wt/det-old/.git"

# 2. Clean detached ancestor within grace (fresh) -> KEEP
"$real_git" -C "$T_REPO" worktree add -q --detach "$T_ROOT/wt/det-fresh" "$base_head"

# 3. Dirty detached ancestor older than grace -> KEEP
"$real_git" -C "$T_REPO" worktree add -q --detach "$T_ROOT/wt/det-dirty" "$base_head"
printf 'dirty\n' >"$T_ROOT/wt/det-dirty/untracked.txt"
touch -d "2 days ago" "$T_ROOT/wt/det-dirty/.git" 2>/dev/null || touch -t 202001010000 "$T_ROOT/wt/det-dirty/.git"

# 4. Detached non-ancestor older than grace -> KEEP
"$real_git" -C "$T_REPO" worktree add -q --detach "$T_ROOT/wt/det-unlanded" "$base_head"
printf 'local\n' >"$T_ROOT/wt/det-unlanded/local.txt"
"$real_git" -C "$T_ROOT/wt/det-unlanded" add local.txt
"$real_git" -C "$T_ROOT/wt/det-unlanded" commit -q -m "detached unlanded"
touch -d "2 days ago" "$T_ROOT/wt/det-unlanded/.git" 2>/dev/null || touch -t 202001010000 "$T_ROOT/wt/det-unlanded/.git"

run_reaper
expect_status "detached-rules pass" 0
expect_absent "old clean detached ancestor reaped" "$T_ROOT/wt/det-old"
expect_exists "fresh detached ancestor kept" "$T_ROOT/wt/det-fresh"
expect_exists "dirty detached ancestor kept" "$T_ROOT/wt/det-dirty"
expect_exists "unlanded detached commit kept" "$T_ROOT/wt/det-unlanded"

if [[ "$failures" -ne 0 ]]; then
  printf '%s reaper test(s) failed\n' "$failures" >&2
  exit 1
fi
printf 'all reaper tests passed\n'
