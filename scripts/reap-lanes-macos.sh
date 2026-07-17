#!/usr/bin/env bash
# Install and manage the repository-owned RPE lane reaper LaunchAgent.
set -uo pipefail

LABEL="com.asheptunov.rpe-lane-cleanup"
PATH_VALUE="/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin"
LAUNCHCTL="${RPE_LAUNCHCTL:-launchctl}"

usage() {
  echo "usage: scripts/reap-lanes-macos.sh install|status|uninstall" >&2
}

[[ "$#" -eq 1 ]] || { usage; exit 2; }
case "$1" in install|status|uninstall) COMMAND="$1" ;; *) usage; exit 2 ;; esac

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" 2>/dev/null && pwd -P)" || {
  echo "cannot resolve script directory" >&2
  exit 1
}
DEFAULT_REPO="$(cd "$SCRIPT_DIR/.." 2>/dev/null && pwd -P)" || {
  echo "cannot resolve repository" >&2
  exit 1
}
REPO="${RPE_REPO:-$DEFAULT_REPO}"
REPO="$(cd "$REPO" 2>/dev/null && pwd -P)" || {
  echo "repository not found: $REPO" >&2
  exit 1
}
HOME_PATH="$(cd "$HOME" 2>/dev/null && pwd -P)" || {
  echo "home directory not found: $HOME" >&2
  exit 1
}
REAPER="$REPO/scripts/reap-lanes.sh"
AGENT_DIR="$HOME_PATH/Library/LaunchAgents"
PLIST="$AGENT_DIR/$LABEL.plist"
LOG_DIR="${RPE_LOG_DIR:-$HOME_PATH/scratch/rpe-cleanup}"
DOMAIN="gui/$(id -u)"

xml_escape() {
  printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' -e 's/"/\&quot;/g' -e "s/'/\&apos;/g"
}

write_plist() {
  local destination="$1" label="$2" stdout_path="$3" stderr_path="$4" mode="$5"
  local label_xml repo_xml reaper_xml home_xml log_xml stdout_xml stderr_xml command_xml
  label_xml="$(xml_escape "$label")"
  repo_xml="$(xml_escape "$REPO")"
  reaper_xml="$(xml_escape "$REAPER")"
  home_xml="$(xml_escape "$HOME_PATH")"
  log_xml="$(xml_escape "$LOG_DIR")"
  stdout_xml="$(xml_escape "$stdout_path")"
  stderr_xml="$(xml_escape "$stderr_path")"

  if [[ "$mode" == "probe" ]]; then
    command_xml="$(xml_escape '/bin/bash "$1" --dry-run; rc=$?; tmp="${2}.tmp.$$"; printf "%s\n" "$rc" > "$tmp"; mv "$tmp" "$2"; exit "$rc"')"
    result_xml="$(xml_escape "$PROBE_RESULT")"
    cat >"$destination" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label_xml</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/bash</string><string>-c</string><string>$command_xml</string>
    <string>rpe-lane-reaper-probe</string><string>$reaper_xml</string><string>$result_xml</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>$PATH_VALUE</string>
    <key>HOME</key><string>$home_xml</string>
    <key>RPE_REPO</key><string>$repo_xml</string>
    <key>RPE_LOG_DIR</key><string>$log_xml</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><false/>
  <key>StandardOutPath</key><string>$stdout_xml</string>
  <key>StandardErrorPath</key><string>$stderr_xml</string>
</dict>
</plist>
EOF
  else
    cat >"$destination" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label_xml</string>
  <key>ProgramArguments</key>
  <array><string>/bin/bash</string><string>$reaper_xml</string></array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>$PATH_VALUE</string>
    <key>HOME</key><string>$home_xml</string>
    <key>RPE_REPO</key><string>$repo_xml</string>
    <key>RPE_LOG_DIR</key><string>$log_xml</string>
  </dict>
  <key>RunAtLoad</key><false/>
  <key>StartCalendarInterval</key><dict><key>Minute</key><integer>47</integer></dict>
  <key>StandardOutPath</key><string>$stdout_xml</string>
  <key>StandardErrorPath</key><string>$stderr_xml</string>
</dict>
</plist>
EOF
  fi
}

validate_repo() {
  local top first_worktree
  [[ -x "$REAPER" ]] || { echo "canonical reaper is missing or not executable: $REAPER" >&2; return 1; }
  top="$(git -C "$REPO" rev-parse --show-toplevel 2>/dev/null)" || {
    echo "not a Git checkout: $REPO" >&2
    return 1
  }
  top="$(cd "$top" 2>/dev/null && pwd -P)" || return 1
  [[ "$top" == "$REPO" && -f "$REPO/AGENTS.md" ]] || {
    echo "does not look like the RawPhotoEditor checkout root: $REPO" >&2
    return 1
  }
  first_worktree="$(git -C "$REPO" worktree list --porcelain 2>/dev/null | sed -n 's/^worktree //p' | sed -n '1p')"
  first_worktree="$(cd "$first_worktree" 2>/dev/null && pwd -P || true)"
  [[ "$first_worktree" == "$REPO" ]] || {
    echo "installation is allowed only from the primary checkout, not a linked feature worktree" >&2
    return 1
  }
}

refuse_protected_path() {
  local protected
  for protected in "$HOME_PATH/Desktop" "$HOME_PATH/Documents" "$HOME_PATH/Downloads"; do
	case "$REPO" in
	  "$protected"|"$protected"/*)
		echo "refusing LaunchAgent installation from macOS-protected path: $REPO" >&2
		echo "Move the checkout outside Desktop, Documents, or Downloads (for example, to ~/src); do not grant Full Disk Access to a shell." >&2
		return 1
		;;
	esac
  done
  return 0
}

PROBE_LABEL=""
PROBE_PLIST=""
PROBE_RESULT=""
PROBE_OUT=""
PROBE_ERR=""
PROBE_ACTIVE=0
cleanup_probe() {
  [[ "$PROBE_ACTIVE" -eq 1 ]] || return 0
  "$LAUNCHCTL" bootout "$DOMAIN/$PROBE_LABEL" >/dev/null 2>&1 || true
  rm -f "$PROBE_PLIST" "$PROBE_RESULT" "$PROBE_RESULT".tmp.* "$PROBE_OUT" "$PROBE_ERR"
  PROBE_ACTIVE=0
}
trap cleanup_probe EXIT HUP INT TERM

run_probe() {
  local probe_id timeout elapsed result
  probe_id="${RPE_PROBE_ID:-$$-$(date +%s)}"
  case "$probe_id" in ''|*[!A-Za-z0-9_.-]*) echo "invalid probe id" >&2; return 1 ;; esac
  timeout="${RPE_PROBE_TIMEOUT:-15}"
  case "$timeout" in ''|*[!0-9]*) echo "invalid probe timeout" >&2; return 1 ;; esac
  [[ "$timeout" -gt 0 ]] || { echo "probe timeout must be positive" >&2; return 1; }

  PROBE_LABEL="$LABEL.probe.$probe_id"
  PROBE_PLIST="$AGENT_DIR/$PROBE_LABEL.plist"
  PROBE_RESULT="$LOG_DIR/probe-$probe_id.result"
  PROBE_OUT="$LOG_DIR/probe-$probe_id.out.log"
  PROBE_ERR="$LOG_DIR/probe-$probe_id.err.log"
  PROBE_ACTIVE=1
  rm -f "$PROBE_PLIST" "$PROBE_RESULT" "$PROBE_RESULT".tmp.* "$PROBE_OUT" "$PROBE_ERR"
  write_plist "$PROBE_PLIST" "$PROBE_LABEL" "$PROBE_OUT" "$PROBE_ERR" probe || return 1

  if ! "$LAUNCHCTL" bootstrap "$DOMAIN" "$PROBE_PLIST"; then
    echo "launchd-context probe could not be bootstrapped" >&2
    [[ -s "$PROBE_ERR" ]] && sed 's/^/probe stderr: /' "$PROBE_ERR" >&2
    return 1
  fi

  elapsed=0
  while [[ "$elapsed" -lt "$timeout" && ! -f "$PROBE_RESULT" ]]; do
    sleep 1
    elapsed=$((elapsed + 1))
  done
  if [[ ! -f "$PROBE_RESULT" ]]; then
    echo "launchd-context probe timed out after ${timeout}s" >&2
    [[ -s "$PROBE_OUT" ]] && sed 's/^/probe stdout: /' "$PROBE_OUT" >&2
    [[ -s "$PROBE_ERR" ]] && sed 's/^/probe stderr: /' "$PROBE_ERR" >&2
    return 1
  fi
  result="$(sed -n '1p' "$PROBE_RESULT")"
  if [[ "$result" != "0" || "$(wc -l <"$PROBE_RESULT" | tr -d ' ')" != "1" ]]; then
    echo "launchd-context probe failed with result: ${result:-invalid}" >&2
    [[ -s "$PROBE_OUT" ]] && sed 's/^/probe stdout: /' "$PROBE_OUT" >&2
    [[ -s "$PROBE_ERR" ]] && sed 's/^/probe stderr: /' "$PROBE_ERR" >&2
    return 1
  fi
  echo "launchd-context dry-run probe succeeded"
  cleanup_probe
  return 0
}

install_agent() {
  local temporary
  validate_repo || return 1
  refuse_protected_path || return 1
  mkdir -p "$AGENT_DIR" "$LOG_DIR" || return 1
  run_probe || return 1

  temporary="$PLIST.tmp.$$"
  rm -f "$temporary"
  write_plist "$temporary" "$LABEL" "$LOG_DIR/launchd.out.log" "$LOG_DIR/launchd.err.log" real || {
    rm -f "$temporary"
    return 1
  }
  "$LAUNCHCTL" bootout "$DOMAIN/$LABEL" >/dev/null 2>&1 || true
  mv "$temporary" "$PLIST" || return 1
  if ! "$LAUNCHCTL" bootstrap "$DOMAIN" "$PLIST"; then
    echo "failed to bootstrap $LABEL" >&2
    return 1
  fi
  echo "installed $LABEL (hourly at minute 47)"
  echo "plist: $PLIST"
  echo "logs: $LOG_DIR/launchd.out.log and $LOG_DIR/launchd.err.log"
}

status_agent() {
  if [[ ! -f "$PLIST" ]]; then
    echo "$LABEL is not installed (missing $PLIST)" >&2
    return 1
  fi
  echo "plist: $PLIST"
  echo "logs: $LOG_DIR/launchd.out.log and $LOG_DIR/launchd.err.log"
  "$LAUNCHCTL" print "$DOMAIN/$LABEL"
}

uninstall_agent() {
  "$LAUNCHCTL" bootout "$DOMAIN/$LABEL" >/dev/null 2>&1 || true
  rm -f "$PLIST"
  echo "uninstalled $LABEL; run logs preserved in $LOG_DIR"
}

case "$COMMAND" in
  install) install_agent ;;
  status) status_agent ;;
  uninstall) uninstall_agent ;;
esac
