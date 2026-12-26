#!/usr/bin/env bash
# Conservatively reap completed RPE development lanes, their Cargo caches, and
# merged local branches. Compatible with macOS Bash 3.2 and modern Git Bash.
set -uo pipefail

usage() {
  echo "usage: scripts/reap-lanes.sh [--dry-run] [--issue-proof]" >&2
}

DRY_RUN=0
ISSUE_PROOF=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    --issue-proof) ISSUE_PROOF=1 ;;
    *) usage; exit 2 ;;
  esac
done
# Opt-in only: a closed *issue* (as opposed to a terminal PR) is proof enough to
# reclaim a lane only when explicitly requested, never inherited on upgrade.
# The unattended hourly scheduled job does not set this and must not gain this
# destructive power for free (see docs/parallel-lanes.md's Optionality model,
# PR #332).
if [[ "${RPE_REAP_ISSUE_PROOF:-0}" == "1" ]]; then
  ISSUE_PROOF=1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" 2>/dev/null && pwd -P)" || {
  echo "cannot resolve script directory" >&2
  exit 1
}
DEFAULT_REPO="$(cd "$SCRIPT_DIR/.." 2>/dev/null && pwd -P)" || {
  echo "cannot resolve repository from script path" >&2
  exit 1
}
REPO="${RPE_REPO:-$DEFAULT_REPO}"
CACHE_DIR="${RPE_CACHE_DIR:-$HOME/.cache}"
LOG_DIR="${RPE_LOG_DIR:-$HOME/scratch/rpe-cleanup}"
ARCHIVE_DIR="${RPE_ARCHIVE_DIR:-$HOME/scratch/rpe-lane-archive}"
MIN_AGE_SECS="${RPE_REAP_MIN_AGE_SECS:-1800}"
DETACHED_MIN_AGE_SECS="${RPE_REAP_DETACHED_MIN_AGE_SECS:-86400}"

mkdir -p "$LOG_DIR" || { echo "cannot create log directory: $LOG_DIR" >&2; exit 1; }
LOG="$LOG_DIR/reap-$(date +%Y-%m-%d).log"
STATE_DIR=""
LOCK_DIR=""
LOCK_HELD=0
ACTION_FAILURE=0

ts() { date '+%Y-%m-%d %H:%M:%S'; }
log() { printf '%s %s\n' "$(ts)" "$*" | tee -a "$LOG"; }

cleanup() {
  if [[ "$LOCK_HELD" -eq 1 && -n "$LOCK_DIR" ]]; then
    rmdir "$LOCK_DIR" >/dev/null 2>&1 || true
  fi
  if [[ -n "$STATE_DIR" && -d "$STATE_DIR" ]]; then
    rm -rf "$STATE_DIR"
  fi
}
trap cleanup EXIT HUP INT TERM

# Read-only Git commands must not refresh an index during a dry-run.
if [[ "$DRY_RUN" -eq 1 ]]; then
  export GIT_OPTIONAL_LOCKS=0
fi

REPO="$(cd "$REPO" 2>/dev/null && pwd -P)" || {
  echo "repository not found: $REPO (set RPE_REPO)" >&2
  exit 1
}

top="$(git -C "$REPO" rev-parse --show-toplevel 2>/dev/null)" || {
  echo "not a git repository: $REPO" >&2
  exit 1
}
top="$(cd "$top" 2>/dev/null && pwd -P)" || {
  echo "cannot resolve repository root: $top" >&2
  exit 1
}
[[ "$top" == "$REPO" ]] || {
  echo "RPE_REPO must name the checkout root: $REPO" >&2
  exit 1
}
[[ -f "$REPO/AGENTS.md" ]] || {
  echo "does not look like the Spiteroom repository: $REPO" >&2
  exit 1
}
origin_url="$(git -C "$REPO" remote get-url origin 2>/dev/null)" || {
  echo "Spiteroom origin is missing or unreadable: $REPO" >&2
  exit 1
}
case "$origin_url" in
  git@github.com:asheptunov/spiteroom|git@github.com:asheptunov/spiteroom.git|\
  https://github.com/asheptunov/spiteroom|https://github.com/asheptunov/spiteroom.git) ;;
  *) echo "refusing non-RPE origin: $origin_url" >&2; exit 1 ;;
esac

cache_root=""
if [[ -d "$CACHE_DIR" ]]; then
  cache_root="$(cd "$CACHE_DIR" 2>/dev/null && pwd -P)" || {
    echo "cannot resolve cache root: $CACHE_DIR" >&2
    exit 1
  }
else
  cache_parent="$(dirname "$CACHE_DIR")"
  cache_base="$(basename "$CACHE_DIR")"
  cache_parent="$(cd "$cache_parent" 2>/dev/null && pwd -P)" || {
    echo "cannot resolve cache parent: $CACHE_DIR" >&2
    exit 1
  }
  cache_root="$cache_parent/$cache_base"
fi

STATE_DIR="$(mktemp -d "$LOG_DIR/reap-state.XXXXXX")" || {
  echo "cannot create cleanup state directory" >&2
  exit 1
}
WORKTREES="$STATE_DIR/worktrees.tsv"
PRS="$STATE_DIR/prs.tsv"
REMOVED="$STATE_DIR/removed.paths"
: >"$WORKTREES"
: >"$PRS"
: >"$REMOVED"

if [[ "$DRY_RUN" -eq 0 ]]; then
  lock_id="$(printf '%s' "$REPO" | cksum | sed 's/[[:space:]].*$//')"
  [[ -n "$lock_id" ]] || { log "FAIL: could not derive repository lock id"; exit 1; }
  LOCK_DIR="$LOG_DIR/lock-$lock_id.d"
  if ! mkdir "$LOCK_DIR" 2>/dev/null; then
    if [[ -d "$LOCK_DIR" ]]; then
      log "already running for repository: $REPO"
      exit 0
    fi
    log "FAIL: could not create repository lock: $LOCK_DIR"
    exit 1
  fi
  LOCK_HELD=1
fi

log "=== reap-lanes start (dry_run=$DRY_RUN) repo=$REPO ==="

# A real run must refresh remote state before any destructive action. A dry-run
# intentionally uses existing refs so it cannot mutate repository state.
if [[ "$DRY_RUN" -eq 0 ]]; then
  if ! git -C "$REPO" fetch --prune origin >>"$LOG" 2>&1; then
    log "FAIL: git fetch --prune origin failed; no cleanup performed"
    exit 1
  fi
else
  log "DRY-RUN: fetch/prune skipped"
fi

PORCELAIN="$STATE_DIR/worktrees.porcelain"
if ! git -C "$REPO" worktree list --porcelain >"$PORCELAIN" 2>>"$LOG"; then
  log "FAIL: could not enumerate worktrees; no cleanup performed"
  exit 1
fi

# The repository containing this script is known from its location even if a
# later Git metadata read fails. A registered worktree at this path is always
# protected so the running program cannot delete itself.
script_repo="$DEFAULT_REPO"

resolve_cache_claim() {
  local wt="$1" fallback name config targets target count parent base canonical_parent
  name="$(basename "$wt")"
  fallback="$cache_root/rpe-target-$name"
  config="$wt/.cargo/config.toml"
  target=""
  count=0

  if [[ -f "$config" && ! -L "$config" ]]; then
    targets="$STATE_DIR/targets.$$"
    if sed -n 's/^[[:space:]]*target-dir[[:space:]]*=[[:space:]]*"\([^"]*\)"[[:space:]]*\(#.*\)\{0,1\}$/\1/p' "$config" >"$targets"; then
      count="$(wc -l <"$targets" | tr -d ' ')"
      if [[ "$count" == "1" ]]; then
		IFS= read -r target <"$targets" || target=""
      fi
    fi
    rm -f "$targets"
  fi

  if [[ -n "$target" ]]; then
    case "$target" in
      '~') target="$HOME" ;;
      '~/'*) target="$HOME/${target#~/}" ;;
      /*|[A-Za-z]:/*) ;;
      *) target="$wt/$target" ;;
    esac
    parent="$(dirname "$target")"
    base="$(basename "$target")"
    canonical_parent="$(cd "$parent" 2>/dev/null && pwd -P || true)"
    if [[ "$canonical_parent" == "$cache_root" && "$base" == rpe-target-* && "$base" != "rpe-target-" && ! -L "$target" ]]; then
      printf '%s/%s\n' "$cache_root" "$base"
      return 0
    fi
    log "KEEP cache target for $wt: configured target is outside the allowed direct rpe-target-* cache root, malformed, or a symlink" >&2
  elif [[ -f "$config" ]]; then
    log "KEEP configured cache target for $wt: target-dir is missing, ambiguous, or malformed; using basename fallback only" >&2
  fi

  base="$(basename "$fallback")"
  if [[ "$base" == rpe-target-* && "$base" != "rpe-target-" && ! -L "$fallback" ]]; then
    printf '%s\n' "$fallback"
    return 0
  fi
  log "KEEP cache for $wt: basename fallback is unsafe" >&2
  return 1
}

# Parse complete porcelain records. Fields are carried as full line suffixes,
# preserving spaces in registered external worktree paths.
record_path=""
record_head=""
record_branch=""
record_kind=""
record_count=0
flush_record() {
  local canonical_path claim stored_branch stored_claim
  [[ -n "$record_path" ]] || return 0
  [[ -n "$record_head" ]] || return 1
  case "$record_path$record_head$record_branch" in *$'\t'*) return 1 ;; esac
  canonical_path="$(cd "$record_path" 2>/dev/null && pwd -P || true)"
  [[ -n "$canonical_path" ]] || canonical_path="$record_path"
  claim="$(resolve_cache_claim "$canonical_path" || true)"
  case "$claim" in *$'\t'*) return 1 ;; esac
  stored_branch="${record_branch:--}"
  stored_claim="${claim:--}"
  printf '%s\t%s\t%s\t%s\t%s\n' "$canonical_path" "$record_head" "$stored_branch" "$record_kind" "$stored_claim" >>"$WORKTREES"
  record_count=$((record_count + 1))
  record_path=""; record_head=""; record_branch=""; record_kind=""
  return 0
}

parse_ok=1
while IFS= read -r line || [[ -n "$line" ]]; do
  if [[ -z "$line" ]]; then
    flush_record || parse_ok=0
    continue
  fi
  case "$line" in
    worktree\ *)
      [[ -z "$record_path" ]] || parse_ok=0
      record_path="${line#worktree }"
      ;;
    HEAD\ *) [[ -z "$record_head" ]] || parse_ok=0; record_head="${line#HEAD }" ;;
    branch\ refs/heads/*) [[ -z "$record_kind" ]] || parse_ok=0; record_branch="${line#branch refs/heads/}"; record_kind="branch" ;;
    detached) [[ -z "$record_kind" ]] || parse_ok=0; record_kind="detached" ;;
    bare) [[ -z "$record_kind" ]] || parse_ok=0; record_kind="bare" ;;
    locked|locked\ *|prunable|prunable\ *) ;;
    *) parse_ok=0 ;;
  esac
done <"$PORCELAIN"
flush_record || parse_ok=0
if [[ "$parse_ok" -ne 1 || "$record_count" -eq 0 ]]; then
  log "FAIL: malformed or incomplete worktree enumeration; no cleanup performed"
  exit 1
fi

primary_seen=0
while IFS=$'\t' read -r wt head br kind cache; do
  [[ "$wt" == "$REPO" ]] && primary_seen=1
done <"$WORKTREES"
if [[ "$primary_seen" -ne 1 ]]; then
  log "FAIL: primary checkout missing from complete worktree enumeration; no cleanup performed"
  exit 1
fi

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) ;;
  *)
    if grep -qE '^[A-Za-z]:/' "$WORKTREES"; then
      log "FAIL: repository has Windows-path worktrees that Linux/WSL git cannot inspect; run via Git Bash (scripts/reap-lanes-windows.ps1)"
      exit 1
    fi
    ;;
esac

# gh performs paginated JSON parsing. We still validate every TSV field so
# malformed, truncated, or surprising provider output cannot authorize deletion.
if ! gh api --paginate --method GET \
  'repos/asheptunov/spiteroom/pulls?state=all&per_page=100' \
  --jq '.[] | [.number, (if .state == "open" then "OPEN" elif .merged_at != null then "MERGED" else "CLOSED" end), .head.ref, .head.sha] | @tsv' \
  >"$PRS" 2>>"$LOG"; then
  log "FAIL: GitHub PR lookup failed; no cleanup performed"
  exit 1
fi
pr_parse_ok=1
while IFS=$'\t' read -r number state branch oid extra; do
  [[ -n "$number$state$branch$oid$extra" ]] || continue
  [[ -z "${extra:-}" ]] || pr_parse_ok=0
  case "$number" in ''|*[!0-9]*) pr_parse_ok=0 ;; esac
  case "$state" in OPEN|MERGED|CLOSED) ;; *) pr_parse_ok=0 ;; esac
  [[ -n "$branch" ]] || pr_parse_ok=0
  case "$oid" in
    *[!0-9a-fA-F]*) pr_parse_ok=0 ;;
    *) [[ "${#oid}" -eq 40 || "${#oid}" -eq 64 ]] || pr_parse_ok=0 ;;
  esac
done <"$PRS"
if [[ "$pr_parse_ok" -ne 1 ]]; then
  log "FAIL: invalid GitHub PR data; no cleanup performed"
  exit 1
fi

if ! git -C "$REPO" rev-parse --verify 'refs/heads/main^{commit}' >/dev/null 2>>"$LOG"; then
  log "FAIL: local main is missing or unreadable; no cleanup performed"
  exit 1
fi

origin_main_oid="$(git -C "$REPO" rev-parse --verify 'refs/remotes/origin/main^{commit}' 2>>"$LOG" || true)"

# Return 0 if a path's mtime is older than the given age in seconds (default
# MIN_AGE_SECS). Portable across GNU/BSD/Git Bash.
is_older_than_grace() {
  local target="$1" min_secs="${2:-$MIN_AGE_SECS}" now mtime
  [[ "$min_secs" -le 0 ]] && return 0
  now="$(date +%s)"
  mtime="$(stat -c %Y "$target" 2>/dev/null || stat -f %m "$target" 2>/dev/null || true)"
  case "$mtime" in ''|*[!0-9]*) return 1 ;; esac
  [[ $((now - mtime)) -ge "$min_secs" ]]
}

# Return 0 if a branch reflog shows work beyond initial branch creation
# (e.g., a commit/rebase/merge was made on this branch).
branch_has_recorded_work() {
  local br="$1" count
  count="$(git -C "$REPO" reflog show --format=%H "refs/heads/$br" 2>/dev/null | wc -l | tr -d ' ')"
  case "$count" in ''|*[!0-9]*) return 1 ;; esac
  [[ "$count" -gt 1 ]]
}

# Check whether a clean branch/worktree HEAD is already landed on origin/main:
#   1. Ancestor of origin/main (direct push / fast-forward / merge commit),
#      provided a worktree isn't a freshly created empty lane (< MIN_AGE_SECS
#      old with no recorded commits yet).
#   2. Every commit ahead of origin/main is patch-equivalent on origin/main
#      (`git cherry origin/main <head>` has >=1 `-` and 0 `+`, covering
#      rebased or cherry-picked landings).
# Prints the proof tag ("origin/main-ancestor" or "origin/main-cherry") on stdout.
landed_on_origin_main() {
  local br="$1" head="$2" wt="${3:-}" cherry_out applied=0 unapplied=0 line
  [[ -n "$origin_main_oid" ]] || return 1
  if git -C "$REPO" merge-base --is-ancestor "$head" "$origin_main_oid" >/dev/null 2>>"$LOG"; then
    if [[ -z "$wt" ]] || branch_has_recorded_work "$br" || is_older_than_grace "$wt/.git"; then
      printf 'origin/main-ancestor\n'
      return 0
    fi
    return 1
  fi
  cherry_out="$(git -C "$REPO" cherry "$origin_main_oid" "$head" 2>>"$LOG")" || return 1
  while IFS= read -r line; do
    case "$line" in
      "- "*) applied=$((applied + 1)) ;;
      "+ "*) unapplied=$((unapplied + 1)) ;;
    esac
  done <<EOF
$cherry_out
EOF
  if [[ "$applied" -gt 0 && "$unapplied" -eq 0 ]]; then
    printf 'origin/main-cherry\n'
    return 0
  fi
  return 1
}

OPEN_PR_BRANCHES="$STATE_DIR/open-prs.branches"
awk -F '\t' '$2 == "OPEN" { print $3 }' "$PRS" >"$OPEN_PR_BRANCHES"

has_open_pr() {
  grep -Fqx -- "$1" "$OPEN_PR_BRANCHES"
}

terminal_state_for_oid() {
  awk -F '\t' -v b="$1" -v o="$2" '
    $3 == b && $4 == o {
      if ($2 == "MERGED") { print "MERGED"; found=1; exit 0 }
      if ($2 == "CLOSED") { closed=1 }
    }
    END { if (!found && closed) { print "CLOSED"; exit 0 } if (!found) exit 1 }
  ' "$PRS"
}

# Extract an issue number from a lane, per docs/parallel-lanes.md's branch
# convention
# (fix/issue-232-fixture-checksums, feat/issue-276-versions-gui). Branch name
# is tried first, falling back to the lane directory name (issue-232). A lane
# that matches neither yields no issue number and must be treated exactly as
# it is today -- this is an additional proof source, never a relaxation.
issue_number_for_lane() {
  local branch="$1" dir_name="$2" n
  case "$branch" in
    */issue-[0-9]*|issue-[0-9]*)
      n="${branch##*issue-}"; n="${n%%-*}"
      case "$n" in ''|*[!0-9]*) ;; *) printf '%s\n' "$n"; return 0 ;; esac
      ;;
  esac
  case "$dir_name" in
    issue-[0-9]*)
      n="${dir_name#issue-}"; n="${n%%-*}"
      case "$n" in ''|*[!0-9]*) ;; *) printf '%s\n' "$n"; return 0 ;; esac
      ;;
  esac
  return 1
}

# Consult `gh issue view` for closed/open state. gh failures of any kind (no
# auth, network, rate limit, missing issue, malformed JSON) are inconclusive
# and must never authorize a reclaim: caller treats a non-zero return as
# "keep". Precedence: only ever called when PR-based proof was absent or
# inconclusive for this lane; issue state never overrides a PR signal.
issue_state_for_number() {
  local n="$1" out state
  out="$(gh issue view "$n" --repo asheptunov/spiteroom --json state,closedAt,title 2>>"$LOG")" || return 1
  state="$(printf '%s' "$out" | tr ',' '\n' | sed -n 's/.*"state"[[:space:]]*:[[:space:]]*"\([A-Z]*\)".*/\1/p' | head -n1)"
  case "$state" in OPEN|CLOSED) printf '%s\n' "$state"; return 0 ;; esac
  return 1
}

# Archive-then-delete, never the reverse: a closed issue does not prove a
# dirty lane's contents are safe to lose, so the issue-proof reclaim path must
# be reversible. Write uncommitted.patch, untracked.txt, meta.txt, and
# RESTORE.md before any deletion is attempted. Any write failure aborts the
# archive (and the caller must then keep the lane, never delete first).
archive_lane() {
  local wt="$1" branch="$2" head_sha="$3" issue_num="$4" issue_state="$5" out
  local upstream="" pushed="no"
  out="$ARCHIVE_DIR/$(basename "$wt")-$(date -u +%Y%m%dT%H%M%SZ)"
  mkdir -p "$out" || { log "FAIL: could not create archive dir $out"; return 1; }

  if git -C "$wt" diff HEAD >"$out/uncommitted.patch" 2>>"$LOG"; then
    [[ -s "$out/uncommitted.patch" ]] || rm -f "$out/uncommitted.patch"
  else
    log "FAIL: could not write uncommitted.patch for $wt"
    return 1
  fi

  if ! git -C "$wt" status --porcelain --untracked-files=all 2>>"$LOG" \
      | sed -n 's/^?? //p' >"$out/untracked.txt"; then
    log "FAIL: could not write untracked.txt for $wt"
    return 1
  fi

  upstream="$(git -C "$wt" for-each-ref --format='%(upstream:short)' "refs/heads/$branch" 2>>"$LOG")"
  [[ -n "$upstream" ]] && pushed="yes (upstream $upstream)"

  {
    printf 'lane path: %s\n' "$wt"
    printf 'branch: %s\n' "$branch"
    printf 'head sha: %s\n' "$head_sha"
    printf 'pushed: %s\n' "$pushed"
    printf 'issue: #%s (%s)\n' "$issue_num" "$issue_state"
    printf 'reclaim timestamp (UTC): %s\n' "$(date -u '+%Y-%m-%d %H:%M:%S')"
  } >"$out/meta.txt" || { log "FAIL: could not write meta.txt for $wt"; return 1; }

  {
    printf '# Restoring %s\n\n' "$(basename "$wt")"
    printf 'git worktree add %s %s\n' "$wt" "$branch"
    printf 'git branch %s %s   # if the branch itself was also deleted\n' "$branch" "$head_sha"
    if [[ -f "$out/uncommitted.patch" ]]; then
      printf 'git -C %s apply %s\n' "$wt" "$out/uncommitted.patch"
    else
      printf '# no uncommitted.patch was written: tree was clean at reclaim time\n'
    fi
    printf '# untracked files (see untracked.txt) are not archived by content and are not restored by this script.\n'
  } >"$out/RESTORE.md" || { log "FAIL: could not write RESTORE.md for $wt"; return 1; }

  printf '%s\n' "$out"
  return 0
}

is_removed() { grep -Fqx -- "$1" "$REMOVED"; }
remaining_claims() {
  local wanted="$1" wt head br kind cache count=0
  while IFS=$'\t' read -r wt head br kind cache; do
    [[ "$cache" != "-" && "$cache" == "$wanted" ]] || continue
    is_removed "$wt" || count=$((count + 1))
  done <"$WORKTREES"
  printf '%s\n' "$count"
}

safe_cache_path() {
  local path="$1" parent base canonical_parent
  [[ -n "$path" && ! -L "$path" ]] || return 1
  parent="$(dirname "$path")"; base="$(basename "$path")"
  canonical_parent="$(cd "$parent" 2>/dev/null && pwd -P || true)"
  [[ "$canonical_parent" == "$cache_root" && "$base" == rpe-target-* && "$base" != "rpe-target-" ]]
}

remove_cache() {
  local cache="$1" reason="$2"
  [[ -e "$cache" || -L "$cache" ]] || return 0
  if ! safe_cache_path "$cache" || [[ ! -d "$cache" ]]; then
    log "KEEP cache $cache: not a safe real rpe-target-* directory"
    return 0
  fi
  if [[ "$DRY_RUN" -eq 1 ]]; then
    log "DRY-RUN would: remove $reason cache $cache"
  elif rm -rf -- "$cache" >>"$LOG" 2>&1; then
    log "DID: remove $reason cache $cache"
  else
    log "FAIL: could not remove cache $cache"
    ACTION_FAILURE=1
  fi
}

# Worktrees are considered only after all claims and proof data are complete.
while IFS=$'\t' read -r wt head br kind cache; do
  [[ "$br" == "-" ]] && br=""
  [[ "$cache" == "-" ]] && cache=""
  keep_reason=""
  proof_state=""
  proof_oid=""
  name="$(basename "$wt")"

  [[ "$wt" == "$REPO" ]] && keep_reason="is primary checkout"
  [[ -z "$keep_reason" && -n "$script_repo" && "$wt" == "$script_repo" ]] && keep_reason="contains the running cleanup script"
  if [[ -z "$keep_reason" && "$kind" == "detached" ]]; then
    # A clean detached-HEAD worktree whose commit is already on origin/main and
    # older than DETACHED_MIN_AGE_SECS (default 24h) is a completed tag/baseline
    # checkout and safe to reclaim. Fresh, dirty, or unlanded detached trees stay.
    if [[ -z "$origin_main_oid" ]] || ! git -C "$REPO" merge-base --is-ancestor "$head" "$origin_main_oid" >/dev/null 2>>"$LOG"; then
      keep_reason="detached HEAD is not an ancestor of origin/main"
    elif ! is_older_than_grace "$wt/.git" "$DETACHED_MIN_AGE_SECS"; then
      keep_reason="detached HEAD is within grace period"
    else
      status_output="$STATE_DIR/status.$$"
      if ! git -C "$wt" status --porcelain --untracked-files=all >"$status_output" 2>>"$LOG"; then
        keep_reason="worktree status unreadable"
      elif [[ -s "$status_output" ]]; then
        keep_reason="dirty tracked or untracked content"
      else
        proof_state="detached-origin/main-ancestor"
        proof_oid="$head"
      fi
      rm -f "$status_output"
    fi
  elif [[ -z "$keep_reason" && ( "$kind" != "branch" || -z "$br" ) ]]; then
    keep_reason="detached, bare, or unreadable HEAD"
  fi
  [[ -z "$keep_reason" && "$kind" == "branch" && "$br" == "main" ]] && keep_reason="is main"

  if [[ -z "$keep_reason" && "$kind" == "branch" ]] && has_open_pr "$br"; then
    keep_reason="OPEN PR with the same branch name"
  fi

  # Existing PR proof (open-PR check above, terminal-state checks below) always
  # wins outright; issue proof is consulted only where PR proof is absent or
  # inconclusive, and only when explicitly opted in. This determines
  # issue_num/issue_state up front so both the dirty-lane path below and the
  # no-terminal-PR path further down can use the same lookup.
  issue_num=""
  issue_state=""
  if [[ -z "$keep_reason" && "$kind" == "branch" && "$ISSUE_PROOF" -eq 1 ]]; then
    issue_num="$(issue_number_for_lane "$br" "$name" || true)"
    if [[ -n "$issue_num" ]]; then
      issue_state="$(issue_state_for_number "$issue_num" || true)"
      if [[ "$issue_state" == "OPEN" ]]; then
        keep_reason="issue #$issue_num is OPEN (positive signal to keep, not just absent proof)"
      fi
    fi
  fi

  if [[ -z "$keep_reason" && "$kind" == "branch" ]]; then
    status_output="$STATE_DIR/status.$$"
    if ! git -C "$wt" status --porcelain --untracked-files=all >"$status_output" 2>>"$LOG"; then
      keep_reason="worktree status unreadable"
    elif [[ -s "$status_output" ]]; then
      if [[ "$ISSUE_PROOF" -eq 1 && -n "$issue_num" && "$issue_state" == "CLOSED" ]]; then
        if [[ "$DRY_RUN" -eq 1 ]]; then
          archive_path="$ARCHIVE_DIR/$name-<UTC timestamp>"
          log "DRY-RUN would: archive lane to $archive_path then git worktree remove --force $wt"
          log "REAP worktree $name via issue proof (path=$wt branch=$br issue=#$issue_num state=CLOSED head=$head): would archive to $archive_path"
          printf '%s\n' "$wt" >>"$REMOVED"
          continue
        fi
        archive_path="$(archive_lane "$wt" "$br" "$head" "$issue_num" "$issue_state")"
        if [[ -n "$archive_path" ]]; then
          log "REAP worktree $name via issue proof (path=$wt branch=$br issue=#$issue_num state=CLOSED head=$head): archived to $archive_path"
          if git -C "$REPO" worktree remove --force -- "$wt" >>"$LOG" 2>&1; then
            printf '%s\n' "$wt" >>"$REMOVED"
            log "DID: remove worktree $wt"
            if [[ -n "$cache" && "$(remaining_claims "$cache")" -eq 0 ]]; then
              remove_cache "$cache" "unclaimed owner"
            fi
          else
            log "FAIL: worktree removal failed for $wt; directory, cache, and branch retained"
            ACTION_FAILURE=1
          fi
          continue
        fi
        # Archive failed: abort this lane and keep it, never delete first.
        log "KEEP worktree $name: archive write failed for issue-proof reclaim; lane retained"
        keep_reason="archive write failed for issue-proof reclaim"
      else
        keep_reason="dirty tracked or untracked content"
      fi
    fi
    rm -f "$status_output"
  fi

  if [[ -z "$keep_reason" && "$kind" == "branch" ]]; then
    upstream_file="$STATE_DIR/upstream.$$"
    if ! git -C "$REPO" for-each-ref --format='%(upstream)' "refs/heads/$br" >"$upstream_file" 2>>"$LOG"; then
      keep_reason="upstream metadata is unreadable"
      upstream_ref=""
      upstream_lines=0
    else
      upstream_ref="$(sed -n '1p' "$upstream_file")"
      upstream_lines="$(sed '/^$/d' "$upstream_file" | wc -l | tr -d ' ')"
    fi
    rm -f "$upstream_file"
    if [[ -n "$keep_reason" ]]; then
      :
    elif [[ "$upstream_lines" -gt 1 ]]; then
      keep_reason="ambiguous upstream"
    elif [[ -n "$upstream_ref" && "$upstream_ref" != "refs/remotes/origin/main" ]]; then
      if [[ "$upstream_ref" != "refs/remotes/origin/$br" ]]; then
		keep_reason="upstream does not match the fetched origin branch"
		upstream_oid=""
      else
		upstream_oid="$(git -C "$REPO" rev-parse --verify "$upstream_ref^{commit}" 2>>"$LOG" || true)"
      fi
      if [[ -n "$keep_reason" ]]; then
		:
      elif [[ -z "$upstream_oid" ]]; then
		if git -C "$REPO" show-ref --verify --quiet "$upstream_ref"; then
		  keep_reason="upstream is unreadable"
		else
		  # Configured upstream whose remote-tracking ref is gone: the normal
		  # end state once a PR merges and origin's branch is deleted. Fall
		  # back to exact-HEAD terminal-PR proof or landed-on-origin/main proof.
		  proof_state="$(terminal_state_for_oid "$br" "$head" || landed_on_origin_main "$br" "$head" "$wt" || true)"
		  proof_oid="$head"
		  [[ -n "$proof_state" ]] || keep_reason="upstream deleted and no terminal PR or origin/main proof matches local HEAD"
		fi
      elif ! git -C "$REPO" merge-base --is-ancestor "$head" "$upstream_oid" >/dev/null 2>>"$LOG"; then
		proof_state="$(landed_on_origin_main "$br" "$head" "$wt" || true)"
		proof_oid="$head"
		[[ -n "$proof_state" ]] || keep_reason="local HEAD is ahead of or unrelated to upstream"
      else
		proof_state="$(terminal_state_for_oid "$br" "$upstream_oid" || landed_on_origin_main "$br" "$head" "$wt" || true)"
		proof_oid="$upstream_oid"
		[[ -n "$proof_state" ]] || keep_reason="no terminal PR or origin/main proof matches fetched upstream"
      fi
    else
      # No feature-branch upstream (or auto-tracked refs/remotes/origin/main
      # from `git worktree add -b <br> origin/main`).
      proof_state="$(terminal_state_for_oid "$br" "$head" || landed_on_origin_main "$br" "$head" "$wt" || true)"
      proof_oid="$head"
      [[ -n "$proof_state" ]] || keep_reason="no upstream and no terminal PR or origin/main proof matches local HEAD"
    fi
  fi

  # Clean lane, but no terminal PR or origin/main proof: fall back to issue
  # proof (still opt-in only). Issue proof never overrides a keep reason
  # already set above (e.g. ambiguous/unreadable upstream, HEAD ahead of
  # upstream) -- those are "still in flight" or "can't tell" signals, not
  # "no proof".
  if [[ -n "$keep_reason" && "$ISSUE_PROOF" -eq 1 && -z "$issue_num" ]]; then
    case "$keep_reason" in
      "no terminal PR or origin/main proof matches fetched upstream"|\
      "no upstream and no terminal PR or origin/main proof matches local HEAD"|\
      "upstream deleted and no terminal PR or origin/main proof matches local HEAD")
        issue_num="$(issue_number_for_lane "$br" "$name" || true)"
        [[ -n "$issue_num" ]] && issue_state="$(issue_state_for_number "$issue_num" || true)"
        ;;
    esac
  fi
  if [[ -n "$keep_reason" && "$ISSUE_PROOF" -eq 1 && -n "$issue_num" ]]; then
    case "$keep_reason" in
      "no terminal PR or origin/main proof matches fetched upstream"|\
      "no upstream and no terminal PR or origin/main proof matches local HEAD"|\
      "upstream deleted and no terminal PR or origin/main proof matches local HEAD")
        if [[ "$issue_state" == "OPEN" ]]; then
          keep_reason="issue #$issue_num is OPEN (positive signal to keep, not just absent proof)"
        elif [[ "$issue_state" == "CLOSED" ]]; then
          if [[ "$DRY_RUN" -eq 1 ]]; then
            archive_path="$ARCHIVE_DIR/$name-<UTC timestamp>"
            log "DRY-RUN would: archive lane to $archive_path then reap it via issue proof"
            log "REAP worktree $name via issue proof (path=$wt branch=$br issue=#$issue_num state=CLOSED head=$head): would archive to $archive_path"
            keep_reason=""
          else
            archive_path="$(archive_lane "$wt" "$br" "$head" "$issue_num" "$issue_state")"
            if [[ -n "$archive_path" ]]; then
              log "REAP worktree $name via issue proof (path=$wt branch=$br issue=#$issue_num state=CLOSED head=$head): archived to $archive_path"
              keep_reason=""
            else
              log "KEEP worktree $name: archive write failed for issue-proof reclaim; lane retained"
              keep_reason="archive write failed for issue-proof reclaim"
            fi
          fi
        fi
        ;;
    esac
  fi

  if [[ -n "$keep_reason" ]]; then
    log "KEEP worktree $name (path=$wt branch=${br:-DETACHED}): $keep_reason"
    continue
  fi

  log "REAP worktree $name (path=$wt branch=${br:-DETACHED} pr=$proof_state proof=$proof_oid head=$head)"
  if [[ "$DRY_RUN" -eq 1 ]]; then
    log "DRY-RUN would: git worktree remove --force $wt"
    printf '%s\n' "$wt" >>"$REMOVED"
    continue
  fi
  if git -C "$REPO" worktree remove --force -- "$wt" >>"$LOG" 2>&1; then
    printf '%s\n' "$wt" >>"$REMOVED"
    log "DID: remove worktree $wt"
    if [[ -n "$cache" && "$(remaining_claims "$cache")" -eq 0 ]]; then
      remove_cache "$cache" "unclaimed owner"
    fi
  else
    log "FAIL: worktree removal failed for $wt; directory, cache, and branch retained"
    ACTION_FAILURE=1
  fi
done <"$WORKTREES"

# A cache is orphaned only when the complete initial enumeration has no
# remaining claimant. Symlinks and non-directories are never deletion targets.
if [[ -d "$cache_root" ]]; then
  for cache in "$cache_root"/rpe-target-*; do
    [[ -e "$cache" || -L "$cache" ]] || continue
    if [[ "$(remaining_claims "$cache")" -eq 0 ]]; then
      remove_cache "$cache" "orphan"
    fi
  done
fi

branch_refs="$STATE_DIR/branches"
if ! git -C "$REPO" for-each-ref --format='%(refname)' refs/heads/ >"$branch_refs" 2>>"$LOG"; then
  log "FAIL: local branch enumeration failed; branches retained"
  ACTION_FAILURE=1
else
  remaining_branches="$STATE_DIR/remaining.branches"
  awk -F '\t' 'FILENAME == ARGV[1] { rem[$0]=1; next } !($1 in rem) && $4 == "branch" && $3 != "-" { print $3 }' \
    "$REMOVED" "$WORKTREES" >"$remaining_branches"
  while IFS= read -r ref || [[ -n "$ref" ]]; do
    case "$ref" in refs/heads/*) br="${ref#refs/heads/}" ;; *) log "KEEP malformed local branch record: $ref"; continue ;; esac
    [[ "$br" == "main" ]] && continue
    if grep -Fqx -- "$br" "$remaining_branches"; then
      log "KEEP branch $br: checked out in a remaining worktree"
      continue
    fi
    if has_open_pr "$br"; then
      log "KEEP branch $br: OPEN PR with the same branch name"
      continue
    fi
    tip="$(git -C "$REPO" rev-parse --verify "$ref^{commit}" 2>>"$LOG" || true)"
    [[ -n "$tip" ]] || { log "KEEP branch $br: tip unreadable"; continue; }
    branch_proof=""
    merged_state="$(terminal_state_for_oid "$br" "$tip" || true)"
    if [[ "$merged_state" == "MERGED" ]]; then
      if git -C "$REPO" merge-base --is-ancestor "$tip" refs/heads/main >/dev/null 2>>"$LOG" \
         || { [[ -n "$origin_main_oid" ]] && git -C "$REPO" merge-base --is-ancestor "$tip" "$origin_main_oid" >/dev/null 2>>"$LOG"; }; then
        branch_proof="MERGED"
      else
        log "KEEP branch $br: exact merged tip is not an ancestor of main or origin/main"
        continue
      fi
    else
      branch_proof="$(landed_on_origin_main "$br" "$tip" || true)"
      if [[ -z "$branch_proof" ]]; then
        log "KEEP branch $br: exact tip lacks MERGED PR or origin/main proof"
        continue
      fi
    fi
    log "REAP branch $br (proof=$branch_proof head=$tip restore: git branch $br $tip)"
    if [[ "$DRY_RUN" -eq 1 ]]; then
      log "DRY-RUN would: git branch -D $br"
    elif git -C "$REPO" branch -D -- "$br" >>"$LOG" 2>&1; then
      log "DID: delete branch $br"
    else
      log "FAIL: could not delete branch $br"
      ACTION_FAILURE=1
    fi
  done <"$branch_refs"
fi

# Registration pruning is last and is skipped after any failed action. In
# particular, a partially failed worktree removal remains registered for the
# next hourly retry.
if [[ "$DRY_RUN" -eq 1 ]]; then
  log "DRY-RUN would: git worktree prune"
elif [[ "$ACTION_FAILURE" -ne 0 ]]; then
  log "KEEP worktree registrations: an earlier action failed"
elif git -C "$REPO" worktree prune >>"$LOG" 2>&1; then
  log "DID: prune stale worktree registrations"
else
  log "FAIL: git worktree prune failed"
  ACTION_FAILURE=1
fi

log "=== reap-lanes done (log: $LOG) ==="
exit "$ACTION_FAILURE"
