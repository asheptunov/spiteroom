#!/usr/bin/env bash
# Install and manage the repository-owned RPE lane reaper systemd user timer on Linux/WSL.
set -uo pipefail

UNIT_NAME="rpe-lane-cleanup"
SYSTEMCTL="${RPE_SYSTEMCTL:-systemctl}"

usage() {
  echo "usage: scripts/reap-lanes-linux.sh install|status|uninstall" >&2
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
UNIT_DIR="$HOME_PATH/.config/systemd/user"
SERVICE="$UNIT_DIR/$UNIT_NAME.service"
TIMER="$UNIT_DIR/$UNIT_NAME.timer"
LOG_DIR="${RPE_LOG_DIR:-$HOME_PATH/scratch/rpe-cleanup}"

systemd_quote() {
  local v="$1"
  v="${v//\\/\\\\}"
  v="${v//\"/\\\"}"
  v="${v//%/%%}"
  printf '"%s"' "$v"
}

case "$COMMAND" in
  install)
    command -v "$SYSTEMCTL" >/dev/null 2>&1 || {
      echo "systemctl is not available; cannot install user timer" >&2
      exit 1
    }
    if ! RPE_REPO="$REPO" RPE_LOG_DIR="$LOG_DIR" /usr/bin/env bash "$REAPER" --dry-run; then
      echo "interactive dry-run preflight failed; timer not installed" >&2
      exit 1
    fi
    mkdir -p "$UNIT_DIR" "$LOG_DIR" || exit 1
    cat >"$SERVICE" <<EOF
[Unit]
Description=Safely reap completed RPE lanes, Cargo caches, and merged local branches

[Service]
Type=oneshot
Environment=HOME=$(systemd_quote "$HOME_PATH")
Environment=PATH=$(systemd_quote "$PATH")
Environment=RPE_REPO=$(systemd_quote "$REPO")
Environment=RPE_LOG_DIR=$(systemd_quote "$LOG_DIR")
ExecStart=/usr/bin/env bash $(systemd_quote "$REAPER")
EOF
    cat >"$TIMER" <<EOF
[Unit]
Description=Run RPE lane reaper hourly at :47

[Timer]
OnCalendar=*-*-* *:47:00
Persistent=true
Unit=$UNIT_NAME.service

[Install]
WantedBy=timers.target
EOF
    "$SYSTEMCTL" --user daemon-reload || exit 1
    "$SYSTEMCTL" --user enable --now "$UNIT_NAME.timer" || exit 1
    echo "installed systemd user timer $UNIT_NAME.timer (hourly at :47)"
    ;;
  status)
    if [[ ! -f "$SERVICE" || ! -f "$TIMER" ]]; then
      echo "timer is not installed"
      exit 1
    fi
    "$SYSTEMCTL" --user is-active "$UNIT_NAME.timer" || exit 1
    result="$("$SYSTEMCTL" --user show "$UNIT_NAME.service" --property=Result --value 2>/dev/null || true)"
    echo "service Result=${result:-none}"
    [[ -z "$result" || "$result" == "success" ]] || exit 2
    ;;
  uninstall)
    if command -v "$SYSTEMCTL" >/dev/null 2>&1; then
      "$SYSTEMCTL" --user disable --now "$UNIT_NAME.timer" >/dev/null 2>&1 || true
    fi
    rm -f "$SERVICE" "$TIMER"
    if command -v "$SYSTEMCTL" >/dev/null 2>&1; then
      "$SYSTEMCTL" --user daemon-reload >/dev/null 2>&1 || true
    fi
    echo "removed $UNIT_NAME systemd user units; logs preserved"
    ;;
esac
