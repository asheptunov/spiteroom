#!/usr/bin/env bash
# One-command machine setup for Spiteroom contributors.
# Installs all components by default, or any subset you choose. Safe to re-run.
#
# Usage:
#   scripts/setup.sh                       # install all components
#   scripts/setup.sh sccache hooks         # install only listed components
#   scripts/setup.sh --only sccache,reaper # install comma-separated subset
#   scripts/setup.sh --skip tools          # install all except listed component(s)
#   scripts/setup.sh --list                # list available components
set -uo pipefail

ALL_COMPONENTS="sccache hooks tools reaper"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"

usage() {
	cat <<'EOF'
Usage: scripts/setup.sh [options] [component ...]

Install per-machine developer tooling for Spiteroom. With no component
arguments, installs every component. Safe to re-run.

Components:
  sccache   Install pinned sccache and write main checkout .cargo/config.toml
            (build cache, cargo gui/rpe aliases, Windows LLD linker if on PATH)
  hooks     Point git core.hooksPath at scripts/hooks (pre-push PR gate)
  tools     Install pinned local CI tools (rustfmt, clippy, llvm-cov, deny, diff-cover)
  reaper    Install the hourly completed-lane reaper for this OS

Options:
  --only LIST   Comma-separated list of components to install (repeatable)
  --skip LIST   Comma-separated list of components to skip (repeatable)
  --list        Print component names and descriptions, then exit
  -h, --help    Show this help
EOF
}

is_known_component() {
	case " $ALL_COMPONENTS " in
	*" $1 "*) return 0 ;;
	*) return 1 ;;
	esac
}

list_contains() {
	case " $1 " in
	*" $2 "*) return 0 ;;
	*) return 1 ;;
	esac
}

add_csv_items() {
	local var_name="$1" raw="$2" item old_ifs="$IFS"
	IFS=','
	# shellcheck disable=SC2086
	set -- $raw
	IFS="$old_ifs"
	if [[ $# -eq 0 ]]; then
		echo "setup: empty component list" >&2
		exit 2
	fi
	for item in "$@"; do
		if [[ -z "$item" ]] || ! is_known_component "$item"; then
			echo "setup: unknown component '${item}'" >&2
			echo "setup: valid components: $ALL_COMPONENTS" >&2
			exit 2
		fi
		eval "local cur=\"\$$var_name\""
		if ! list_contains "$cur" "$item"; then
			eval "$var_name=\"${cur:+$cur }$item\""
		fi
	done
}

only_list=""
skip_list=""
while [[ $# -gt 0 ]]; do
	case "$1" in
	-h | --help)
		usage
		exit 0
		;;
	--list)
		cat <<'EOF'
sccache  Install pinned sccache and configure .cargo/config.toml (cache + aliases)
hooks    Point git core.hooksPath at scripts/hooks (pre-push PR gate)
tools    Install pinned local CI tools (rustfmt, clippy, llvm-cov, deny, diff-cover)
reaper   Install the hourly completed-lane reaper for this OS
EOF
		exit 0
		;;
	--only)
		[[ $# -ge 2 && -n "$2" ]] || { echo "setup: --only requires a component list" >&2; exit 2; }
		add_csv_items only_list "$2"
		shift 2
		;;
	--only=*)
		add_csv_items only_list "${1#--only=}"
		shift
		;;
	--skip)
		[[ $# -ge 2 && -n "$2" ]] || { echo "setup: --skip requires a component list" >&2; exit 2; }
		add_csv_items skip_list "$2"
		shift 2
		;;
	--skip=*)
		add_csv_items skip_list "${1#--skip=}"
		shift
		;;
	-*)
		echo "setup: unknown option '$1'" >&2
		usage >&2
		exit 2
		;;
	*)
		add_csv_items only_list "$1"
		shift
		;;
	esac
done

selected=""
base_list="${only_list:-$ALL_COMPONENTS}"
for comp in $ALL_COMPONENTS; do
	if list_contains "$base_list" "$comp" && ! list_contains "$skip_list" "$comp"; then
		selected="${selected:+$selected }$comp"
	fi
done

if [[ -z "$selected" ]]; then
	echo "setup: no components selected" >&2
	exit 2
fi

common_dir="$(cd "$repo_root" && git rev-parse --git-common-dir 2>/dev/null || true)"
if [[ -n "$common_dir" ]]; then
	main_checkout="$(cd "$repo_root" && cd "$common_dir/.." && pwd -P)"
else
	main_checkout="$repo_root"
fi

run_reaper() {
	local os="${RPE_SETUP_OS:-$(uname -s)}"
	case "$os" in
	Darwin)
		/bin/bash "$main_checkout/scripts/reap-lanes-macos.sh" install
		;;
	Linux)
		bash "$main_checkout/scripts/reap-lanes-linux.sh" install
		;;
	MINGW* | MSYS* | CYGWIN*)
		local ps_script="$main_checkout/scripts/reap-lanes-windows.ps1"
		if command -v cygpath >/dev/null 2>&1; then
			ps_script="$(cygpath -w "$ps_script")"
		fi
		"${RPE_POWERSHELL:-powershell.exe}" -NoProfile -ExecutionPolicy Bypass -File "$ps_script" install
		;;
	*)
		echo "setup: unsupported OS for automatic reaper install: $os" >&2
		return 1
		;;
	esac
}

run_component() {
	case "$1" in
	sccache) bash "$repo_root/scripts/setup-sccache.sh" ;;
	hooks) bash "$repo_root/scripts/ci/check-hooks.sh" --install ;;
	tools) bash "$repo_root/scripts/ci/bootstrap-tools.sh" ;;
	reaper) run_reaper ;;
	esac
}

summary=""
failures=0
for comp in $selected; do
	printf '\n==> setup: %s\n' "$comp"
	if run_component "$comp"; then
		summary="${summary}$(printf '  %-8s PASS' "$comp")\n"
	else
		summary="${summary}$(printf '  %-8s FAIL' "$comp")\n"
		failures=$((failures + 1))
	fi
done

printf '\nsetup summary:\n%b' "$summary"
if ((failures)); then
	exit 1
fi
