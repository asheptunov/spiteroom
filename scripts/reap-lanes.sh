#!/usr/bin/env bash
# reap-lanes.sh — reclaim disk from stale RPE lanes (worktrees, target caches, merged branches).
#
# Reaps ONLY resources that are provably safe to delete:
#   * worktrees under .claude/worktrees/ whose PR is merged/closed AND that are clean
#     (no uncommitted changes, no unpushed commits) — plus each one's ~/.cache/rpe-target-<name> cache
#   * orphan target caches (~/.cache/rpe-target-* with no matching worktree)
#   * local branches whose PR merged AND are fully merged into main (never touches origin)
#
# Never touches: main, worktrees with local work, branches with no PR or unmerged commits, remote branches.
#
# Every deletion is logged (with branch SHAs so anything reapable can be restored) to
# ~/scratch/rpe-cleanup/reap-<date>.log. Restore a reaped branch with:  git branch <name> <sha>
#
# Usage: reap-lanes.sh [--dry-run]
set -uo pipefail

REPO="${RPE_REPO:-/c/Users/andri/Documents/RawPhotoEditor}"
CACHE_DIR="${RPE_CACHE_DIR:-$HOME/.cache}"
WT_DIR="$REPO/.claude/worktrees"
LOG_DIR="$HOME/scratch/rpe-cleanup"
DRY_RUN=0
[[ "${1:-}" == "--dry-run" ]] && DRY_RUN=1

mkdir -p "$LOG_DIR"
LOG="$LOG_DIR/reap-$(date +%Y-%m-%d).log"
ts() { date '+%Y-%m-%d %H:%M:%S'; }
log() { echo "$(ts) $*" | tee -a "$LOG"; }
act() { # act <human msg> <cmd...>
  local msg="$1"; shift
  if [[ $DRY_RUN -eq 1 ]]; then
    log "DRY-RUN would: $msg"
  else
    if "$@" >>"$LOG" 2>&1; then log "DID: $msg"; else log "FAIL: $msg (see log)"; fi
  fi
}

cd "$REPO" || { echo "repo not found: $REPO" >&2; exit 1; }
log "=== reap-lanes start (dry_run=$DRY_RUN) repo=$REPO ==="

# Refresh remote state so PR/branch merge status is accurate.
git fetch --prune origin >>"$LOG" 2>&1 || log "WARN: git fetch failed (continuing with local state)"

# Build branch -> PR state map (MERGED wins over CLOSED wins over OPEN).
declare -A PR_STATE
while IFS=$'\t' read -r br st; do
  [[ -z "$br" ]] && continue
  if [[ "${PR_STATE[$br]:-}" == "MERGED" ]]; then continue; fi
  PR_STATE[$br]="$st"
done < <(gh pr list --state all --limit 300 --json headRefName,state \
           -q '.[] | "\(.headRefName)\t\(.state)"' 2>/dev/null)

is_dead_pr() { # merged or closed
  local st="${PR_STATE[$1]:-NONE}"
  [[ "$st" == "MERGED" || "$st" == "CLOSED" ]]
}

# ---- 1. Reap clean worktrees whose PR is dead ----
declare -A LIVE_CACHE  # cache names still backing a kept worktree
while IFS= read -r wt; do
  name="$(basename "$wt")"
  br="$(git -C "$wt" symbolic-ref --short HEAD 2>/dev/null)"
  cache="$CACHE_DIR/rpe-target-$name"

  keep_reason=""
  if [[ "$br" == "main" ]]; then keep_reason="is main"; fi
  if [[ -z "$keep_reason" ]] && ! is_dead_pr "$br"; then keep_reason="PR state=${PR_STATE[$br]:-NONE} (not merged/closed)"; fi
  if [[ -z "$keep_reason" ]] && [[ -n "$(git -C "$wt" status --porcelain 2>/dev/null)" ]]; then keep_reason="uncommitted changes"; fi
  if [[ -z "$keep_reason" ]]; then
    if ! git -C "$wt" rev-parse --abbrev-ref '@{u}' >/dev/null 2>&1; then
      # No upstream to compare against: can't prove the branch's commits are
      # pushed anywhere, so treat it as unpushed local work and keep it.
      keep_reason="no upstream (can't verify commits are pushed)"
    else
      ahead="$(git -C "$wt" log --oneline '@{u}..' 2>/dev/null | wc -l | tr -d ' ')"
      [[ "$ahead" != "0" ]] && keep_reason="$ahead unpushed commit(s)"
    fi
  fi

  if [[ -n "$keep_reason" ]]; then
    log "KEEP worktree $name (branch=$br): $keep_reason"
    [[ -d "$cache" ]] && LIVE_CACHE["rpe-target-$name"]=1
    continue
  fi

  sha="$(git -C "$wt" rev-parse HEAD 2>/dev/null)"
  log "REAP worktree $name (branch=$br pr=${PR_STATE[$br]:-NONE} head=$sha)"
  act "remove worktree $name" git worktree remove "$wt" --force
  # A transient Windows file lock (editor/antivirus/build handle) can make
  # `git worktree remove` fail partway, leaving an empty husk dir + stale
  # registration. Best-effort clean up the leftover directory; `git worktree
  # prune` below deregisters it. A still-locked dir is retried next run.
  if [[ $DRY_RUN -eq 0 && -d "$wt" ]]; then
    rm -rf "$wt" >>"$LOG" 2>&1 && log "DID: rm leftover worktree dir $name" \
      || log "WARN: worktree dir $name still locked; will retry next run"
  fi
  if [[ -d "$cache" ]]; then act "rm target cache rpe-target-$name" rm -rf "$cache"; fi
done < <(git worktree list --porcelain | awk '/^worktree/{print $2}' | grep "/\.claude/worktrees/")

# Deregister any worktrees whose dirs were removed (including partial failures above).
act "prune stale worktree registrations" git worktree prune

# ---- 2. Reap orphan target caches (no matching worktree left) ----
if [[ -d "$CACHE_DIR" ]]; then
  for cache in "$CACHE_DIR"/rpe-target-*; do
    [[ -e "$cache" ]] || continue
    cname="$(basename "$cache")"; wtname="${cname#rpe-target-}"
    if [[ -n "${LIVE_CACHE[$cname]:-}" ]] || [[ -d "$WT_DIR/$wtname" ]]; then
      continue  # still backing a live worktree
    fi
    log "REAP orphan cache $cname (no worktree $wtname)"
    act "rm orphan cache $cname" rm -rf "$cache"
  done
fi

# ---- 3. Reap local branches whose PR merged AND are fully merged into main ----
mapfile -t MERGED_INTO_MAIN < <(git branch --merged main --format='%(refname:short)')
declare -A IS_MERGED_MAIN; for b in "${MERGED_INTO_MAIN[@]}"; do IS_MERGED_MAIN[$b]=1; done
# branches currently checked out in a worktree can't be deleted; collect them
declare -A WT_BRANCH; while read -r b; do WT_BRANCH[$b]=1; done < <(git worktree list --porcelain | awk '/^branch/{sub("refs/heads/","",$2);print $2}')

while IFS= read -r br; do
  [[ "$br" == "main" ]] && continue
  [[ -n "${WT_BRANCH[$br]:-}" ]] && continue  # checked out somewhere
  st="${PR_STATE[$br]:-NONE}"
  if [[ "$st" != "MERGED" ]]; then log "KEEP branch $br: PR state=$st (only reap MERGED)"; continue; fi
  if [[ -z "${IS_MERGED_MAIN[$br]:-}" ]]; then log "KEEP branch $br: PR merged but not fully merged into main (has extra commits)"; continue; fi
  sha="$(git rev-parse "$br" 2>/dev/null)"
  log "REAP branch $br (pr=MERGED merged-into-main head=$sha  restore: git branch $br $sha)"
  act "delete branch $br" git branch -D "$br"
done < <(git branch --format='%(refname:short)')

log "=== reap-lanes done (log: $LOG) ==="
