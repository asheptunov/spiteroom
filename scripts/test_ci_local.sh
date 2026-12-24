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
		# `--` keeps printf from parsing the leading dashes of the format
		# as options (which aborts the harness under `set -e`).
		printf -- '--- stdout ---\n%s\n--- stderr ---\n%s\n' "$(cat "$tmp/out")" "$(cat "$tmp/err")" >&2
	fi
}

check_contains() {
	local name="$1" file="$2" needle="$3"
	if ! grep -Fq -- "$needle" "$file"; then
		failures+=("$name: missing '$needle'")
	fi
}

new_repo() {
	local dir="$1"
	mkdir -p "$dir/scripts/ci/jobs" "$dir/bin" "$dir/crates/rpe-core/src" "$dir/.github/workflows"
	cp "$repo_root/scripts/ci-local.sh" "$dir/scripts/ci-local.sh"
	cp "$repo_root/scripts/ci/tool-versions.env" "$dir/scripts/ci/tool-versions.env"
	cp "$repo_root/scripts/ci/lib.sh" "$dir/scripts/ci/lib.sh"
	cp "$repo_root/scripts/ci/python.sh" "$dir/scripts/ci/python.sh"
	cp "$repo_root/scripts/ci/jobs/"*.sh "$dir/scripts/ci/jobs/"
	cat >"$dir/scripts/fetch-sample.sh" <<'SH'
#!/usr/bin/env bash
exit 0
SH
	cat >"$dir/scripts/test_fetch_sample.sh" <<'SH'
#!/usr/bin/env bash
exit 0
SH
	chmod +x "$dir/scripts/ci-local.sh" "$dir/scripts/fetch-sample.sh" "$dir/scripts/test_fetch_sample.sh" "$dir/scripts/ci/jobs/"*.sh
	cat >"$dir/bin/python" <<'SH'
#!/usr/bin/env bash
if [[ "${1:-}" == "-c" ]]; then exit 0; fi
if [[ "${1:-}" == "scripts/test_pr_gate.py" ]]; then exit 0; fi
if [[ "${1:-}" == "scripts/pr_gate.py" ]]; then
	{
		printf 'TITLE=%s\n' "$PR_TITLE"
		printf 'BODY=%s\n' "$PR_BODY"
		printf 'CHANGED=%s\n' "$CHANGED_FILES"
	} > gate-env.txt
	exit "${PR_GATE_STATUS:-0}"
fi
if [[ "${1:-}" == "-" ]]; then
	cat >/dev/null
	printf '%s\n' "${DIFF_COVER_STUB_VERSION:-10.3.0}"
	exit 0
fi
exit 0
SH
	# Stub the bare names too — otherwise a system python3 (macOS) can bypass
	# the test double and the gate capture tests read the real gate's output.
	cp "$dir/bin/python" "$dir/bin/python3"
	cat >"$dir/bin/cargo" <<'SH'
#!/usr/bin/env bash
case "$1" in
fmt) exit "${CARGO_FMT_STATUS:-0}" ;;
clippy) exit "${CARGO_CLIPPY_STATUS:-0}" ;;
test) exit "${CARGO_TEST_STATUS:-0}" ;;
llvm-cov) [[ "${2:-}" == "--version" ]] && { echo "cargo-llvm-cov ${CARGO_LLVM_COV_VERSION_STUB:-0.8.7}"; exit 0; }; exit "${CARGO_TEST_STATUS:-0}" ;;
deny) [[ "${2:-}" == "--version" ]] && { [[ "${CARGO_DENY_MISSING:-0}" == 1 ]] && exit 1; echo "cargo-deny ${CARGO_DENY_VERSION_STUB:-0.20.2}"; exit 0; }; exit "${CARGO_DENY_STATUS:-0}" ;;
bench) exit "${CARGO_BENCH_STATUS:-0}" ;;
*) exit 0 ;;
esac
SH
	cat >"$dir/bin/gh" <<'SH'
#!/usr/bin/env bash
if [[ "${GH_PR_VIEW_OK:-0}" == 1 ]]; then
	printf '{"title":"live title","body":"live body","baseRefName":"main"}\n'
	exit 0
fi
exit 1
SH
	chmod +x "$dir/bin/python" "$dir/bin/python3" "$dir/bin/cargo" "$dir/bin/gh"
	(
		cd "$dir"
		git init -q
		git checkout -q -b main
		git config user.email ci-local-test@example.invalid
		git config user.name 'CI Local Test'
		git config core.autocrlf false
		touch README.md scripts/test_pr_gate.py scripts/pr_gate.py crates/rpe-core/src/lib.rs
		git add .
		git commit -q -m initial
		git checkout -q -b feature
	)
}

run_ci() {
	local dir="$1"
	shift
	(
		cd "$dir"
		unset PY
		export RPE_DISK_CHECK=0
		export PATH="$dir/bin:$PATH"
		bash scripts/ci-local.sh "$@"
	)
}

run_ci_command() {
	local dir="$1" command="$2"
	(
		cd "$dir"
		unset PY
		export RPE_DISK_CHECK=0
		export PATH="$dir/bin:$PATH"
		bash -c "$command"
	)
}

r="$tmp/repo-help"
new_repo "$r"
check "list" 0 run_ci "$r" --list
check_contains "list quick-test" "$tmp/out" "quick-test"
check "help" 0 run_ci "$r" --help
check_contains "help mentions body file" "$tmp/out" "--pr-body-file"
check "unknown option" 2 run_ci "$r" --bogus

r="$tmp/repo-blocked"
new_repo "$r"
check "missing selected tool blocks" 3 run_ci_command "$r" 'CARGO_DENY_MISSING=1 bash scripts/ci-local.sh deny'
check_contains "missing selected tool summary" "$tmp/err" "BLOCKED jobs: deny"

r="$tmp/repo-failure"
new_repo "$r"
check "actual failure exits one" 1 run_ci_command "$r" 'CARGO_FMT_STATUS=1 bash scripts/ci-local.sh lint'
check_contains "actual failure summary" "$tmp/err" "FAILED jobs: lint"

r="$tmp/repo-mixed"
new_repo "$r"
check "failure beats blocker" 1 run_ci_command "$r" 'CARGO_FMT_STATUS=1 CARGO_DENY_MISSING=1 bash scripts/ci-local.sh lint deny'
check_contains "mixed failure visible" "$tmp/err" "FAILED jobs: lint"
check_contains "mixed blocker visible" "$tmp/err" "BLOCKED jobs: deny"

r="$tmp/repo-unselected"
new_repo "$r"
check "unselected missing tools ignored" 0 run_ci_command "$r" 'CARGO_DENY_MISSING=1 bash scripts/ci-local.sh transcripts'

r="$tmp/repo-python-resolution"
new_repo "$r"
cp "$r/bin/python" "$r/bin/python3.10"
check "python resolver prefers versioned floor" 0 run_ci_command "$r" 'source scripts/ci/python.sh; resolve_python 3 10'
check_contains "python resolver selected 3.10" "$tmp/out" "$r/bin/python3.10"

r="$tmp/repo-no-pr"
new_repo "$r"
check "absent pr metadata blocks" 3 run_ci "$r" gate
check_contains "absent pr guidance" "$tmp/err" ".git/pr-body.md"

r="$tmp/repo-body"
new_repo "$r"
printf '## How to verify\nrun scripts/ci-local.sh\n' >"$r/body.md"
check "explicit body works without gh" 0 run_ci_command "$r" 'GH_PR_VIEW_OK=0 bash scripts/ci-local.sh --pr-body-file body.md --pr-title "docs: local body" gate'
check_contains "explicit body captured" "$r/gate-env.txt" "BODY=## How to verify"
check_contains "explicit title captured" "$r/gate-env.txt" "TITLE=docs: local body"

r="$tmp/repo-empty-body"
new_repo "$r"
: >"$r/empty.md"
check "empty explicit body exits usage" 2 run_ci "$r" --pr-body-file empty.md gate
check "missing explicit body exits usage" 2 run_ci "$r" --pr-body-file missing.md gate

r="$tmp/repo-base"
new_repo "$r"
(
	cd "$r"
	git checkout -q main
	git checkout -q -b other-base
	git checkout -q feature
	printf 'change\n' >> crates/rpe-core/src/lib.rs
	git add crates/rpe-core/src/lib.rs
	git commit -q -m 'change core'
	printf '## How to verify\nrun it\n' > body.md
)
check "explicit base used" 0 run_ci "$r" --base other-base --pr-body-file body.md gate
check_contains "explicit base changed file" "$r/gate-env.txt" "CHANGED=crates/rpe-core/src/lib.rs"
check_contains "timing summary header" "$tmp/out" "=== timing summary ==="
check_contains "timing summary lists job" "$tmp/out" "gate"
check_contains "timing summary lists step" "$tmp/out" "pr_gate.py"
check_contains "timing summary prints total" "$tmp/out" "Total"

r="$tmp/repo-transcripts-dedup"
new_repo "$r"
check "transcripts skips duplicate trycmd when done" 0 run_ci_command "$r" 'RPE_CLI_TRYCMD_DONE=1 CARGO_TEST_STATUS=1 bash scripts/ci-local.sh transcripts'
check_contains "transcripts notes skipped trycmd" "$tmp/out" "skipping duplicate run"
check "help documents solo mode" 0 run_ci "$r" --help
check_contains "help mentions solo" "$tmp/out" "--solo"

if [[ ${#failures[@]} -gt 0 ]]; then
	printf 'FAILED:\n' >&2
	printf '  - %s\n' "${failures[@]}" >&2
	exit 1
fi
printf 'all ci-local tests passed\n'
