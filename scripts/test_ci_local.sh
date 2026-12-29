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

check_not_contains() {
	local name="$1" file="$2" needle="$3"
	if [[ -f "$file" ]] && grep -Fq -- "$needle" "$file"; then
		failures+=("$name: unexpected '$needle'")
	fi
}

new_repo() {
	local dir="$1"
	mkdir -p "$dir/scripts/ci/jobs" "$dir/bin" \
		"$dir/crates/rpe-core/src" "$dir/crates/rpe-catalog/src" \
		"$dir/crates/rpe-gui/src" "$dir/crates/rpe-cli/src" \
		"$dir/.github/workflows"
	cp "$repo_root/scripts/ci-local.sh" "$dir/scripts/ci-local.sh"
	cp "$repo_root/scripts/ci/tool-versions.env" "$dir/scripts/ci/tool-versions.env"
	cp "$repo_root/scripts/ci/lib.sh" "$dir/scripts/ci/lib.sh"
	cp "$repo_root/scripts/ci/python.sh" "$dir/scripts/ci/python.sh"
	cp "$repo_root/scripts/ci/jobs/"*.sh "$dir/scripts/ci/jobs/"
	touch "$dir/scripts/ci/run_cov_tests.py"
	local stub_script
	for stub_script in \
		fetch-sample.sh test_fetch_sample.sh \
		test_reap_lanes.sh test_check_hooks.sh \
		test_make_macos_bundle.sh test_cpu_semaphore.sh \
		test_toolchain_warning.sh test_setup_sccache.sh test_setup.sh; do
		cat >"$dir/scripts/$stub_script" <<'SH'
#!/usr/bin/env bash
exit 0
SH
		chmod +x "$dir/scripts/$stub_script"
	done
	chmod +x "$dir/scripts/ci-local.sh" "$dir/scripts/ci/jobs/"*.sh
	cat >"$dir/bin/python" <<'SH'
#!/usr/bin/env bash
if [[ "${1:-}" == "-c" ]]; then exit 0; fi
if [[ "${1:-}" == "-m" && "${2:-}" == "diff_cover.diff_cover_tool" ]]; then
	echo "diff_cover" >> test-calls.log
	exit 0
fi
if [[ "${1:-}" == *run_cov_tests.py ]]; then
	case " $* " in
	*" --no-coverage "*) echo "run_cov_tests --no-coverage" >> test-calls.log ;;
	*) echo "run_cov_tests --with-coverage" >> test-calls.log ;;
	esac
	exit 0
fi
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
clippy)
	echo "cargo $*" >> test-calls.log
	exit "${CARGO_CLIPPY_STATUS:-0}"
	;;
test)
	echo "cargo $*" >> test-calls.log
	exit "${CARGO_TEST_STATUS:-0}"
	;;
llvm-cov)
	if [[ "${2:-}" == "--version" ]]; then
		[[ "${CARGO_LLVM_COV_MISSING:-0}" == 1 ]] && exit 1
		echo "cargo-llvm-cov ${CARGO_LLVM_COV_VERSION_STUB:-0.8.7}"
		exit 0
	fi
	echo "cargo $*" >> test-calls.log
	exit "${CARGO_TEST_STATUS:-0}"
	;;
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
		export RPE_CPU_SEM_DIR="$tmp/cpu-sem" # never the machine's real claims
		export RPE_CI_THROTTLE=0 # low priority starves these stubs on a busy machine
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
		export RPE_CPU_SEM_DIR="$tmp/cpu-sem" # never the machine's real claims
		export RPE_CI_THROTTLE=0 # low priority starves these stubs on a busy machine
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

# Windows restarts the script once to share a console; arguments must survive.
check "restart keeps arguments" 2 run_ci_command "$r" 'unset RPE_SHARED_CONSOLE; OSTYPE=msys bash scripts/ci-local.sh --list-nothing "a b"'
check_contains "restart keeps arguments" "$tmp/err" "unknown argument: --list-nothing"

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
check "failure stops early by default (fail-fast)" 1 run_ci_command "$r" 'CARGO_FMT_STATUS=1 CARGO_DENY_MISSING=1 bash scripts/ci-local.sh lint deny'
check_contains "fail-fast failure visible" "$tmp/err" "FAILED jobs: lint"
check_contains "fail-fast notes early stop" "$tmp/err" "stopping early after lint failed"
check_not_contains "fail-fast skips subsequent jobs" "$tmp/err" "BLOCKED jobs: deny"
check "keep-going runs remaining jobs after failure" 1 run_ci_command "$r" 'CARGO_FMT_STATUS=1 CARGO_DENY_MISSING=1 bash scripts/ci-local.sh --keep-going lint deny'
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
check "gate works before opening a PR" 0 run_ci "$r" gate
check_contains "default empty body" "$r/gate-env.txt" "BODY="

r="$tmp/repo-body"
new_repo "$r"
printf '## How to verify\nrun scripts/ci-local.sh\n' >"$r/body.md"
check "explicit body works without gh" 0 run_ci_command "$r" 'GH_PR_VIEW_OK=0 bash scripts/ci-local.sh --pr-body-file body.md --pr-title "docs: local body" gate'
check_contains "explicit body captured" "$r/gate-env.txt" "BODY=## How to verify"
check_contains "explicit title captured" "$r/gate-env.txt" "TITLE=docs: local body"

r="$tmp/repo-empty-body"
new_repo "$r"
: >"$r/empty.md"
check "empty explicit body accepted" 0 run_ci "$r" --pr-body-file empty.md gate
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
check_contains "help mentions coverage" "$tmp/out" "--coverage"
check_contains "help mentions keep-going" "$tmp/out" "--keep-going"

# Diff-scoped coverage: GUI-only change skips LLVM coverage and removes stale reports.
r="$tmp/repo-diff-cov-gui"
new_repo "$r"
(
	cd "$r"
	printf 'fn ui() {}\n' > crates/rpe-gui/src/app.rs
	git add crates/rpe-gui/src/app.rs
	git commit -q -m 'gui change'
	printf 'stale\n' > cobertura.xml
	printf 'stale\n' > diff-cover.md
)
check "gui-only change skips coverage" 0 run_ci_command "$r" 'GH_TOKEN=fake CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check_contains "gui-only runs parallel uninstrumented runner" "$r/test-calls.log" "run_cov_tests --no-coverage"
check_not_contains "gui-only skips instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"
check_not_contains "gui-only skips diff_cover" "$r/test-calls.log" "diff_cover"
check_contains "gui-only logs skip reason" "$tmp/out" "skipping LLVM coverage"
if [[ -e "$r/cobertura.xml" || -e "$r/diff-cover.md" ]]; then
	failures+=("gui-only did not remove stale coverage artifacts")
fi

# RPE_COV_PARALLEL=0 on a GUI-only branch falls back to plain cargo test.
rm -f "$r/test-calls.log"
check "gui-only parallel=0 falls back to cargo test" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_COV_PARALLEL=0 CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check_contains "gui-only parallel=0 runs plain cargo test" "$r/test-calls.log" "cargo test --workspace --no-fail-fast"
check_not_contains "gui-only parallel=0 skips run_cov_tests" "$r/test-calls.log" "run_cov_tests"

# RPE_TEST_PARTITION runs one part of the tests; only the first part runs the shell suites.
rm -f "$r/test-calls.log"
check "partition 2/2 passes" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_TEST_PARTITION=2/2 CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check_contains "partition 2/2 runs the parallel runner" "$r/test-calls.log" "run_cov_tests --no-coverage"
check_not_contains "partition 2/2 skips shell suites" "$tmp/out" "shell: test_reap_lanes.sh"
check "partition 1/2 passes" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_TEST_PARTITION=1/2 CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check_contains "partition 1/2 runs shell suites" "$tmp/out" "shell: test_reap_lanes.sh"
rm -f "$r/test-calls.log"
check "malformed partition fails" 2 run_ci_command "$r" 'GH_TOKEN=fake RPE_TEST_PARTITION=2 CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check "partition with coverage fails" 2 run_ci_command "$r" 'GH_TOKEN=fake RPE_TEST_PARTITION=1/2 bash scripts/ci-local.sh --coverage --base main test'
check "partition with plain cargo test fails" 2 run_ci_command "$r" 'GH_TOKEN=fake RPE_TEST_PARTITION=1/2 RPE_COV_PARALLEL=0 CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
if [[ -e "$r/test-calls.log" ]]; then
	failures+=("a rejected partition still ran tests")
fi

# --coverage forces LLVM coverage + diff-cover even on a GUI-only branch.
rm -f "$r/test-calls.log"
check "force coverage flag overrides skip" 0 run_ci_command "$r" 'GH_TOKEN=fake bash scripts/ci-local.sh --coverage --base main test'
check_contains "force coverage runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"
check_contains "force coverage runs diff_cover" "$r/test-calls.log" "diff_cover"

# CLI-only change also skips coverage.
r="$tmp/repo-diff-cov-cli"
new_repo "$r"
(
	cd "$r"
	printf 'fn main() {}\n' > crates/rpe-cli/src/main.rs
	git add crates/rpe-cli/src/main.rs
	git commit -q -m 'cli change'
)
check "cli-only change skips coverage" 0 run_ci_command "$r" 'GH_TOKEN=fake bash scripts/ci-local.sh --base main test'
check_contains "cli-only runs parallel uninstrumented runner" "$r/test-calls.log" "run_cov_tests --no-coverage"
check_not_contains "cli-only skips instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"

# Covered crate committed change skips coverage by default (coverage is opt-in).
r="$tmp/repo-diff-cov-core"
new_repo "$r"
(
	cd "$r"
	printf 'pub fn f() {}\n' >> crates/rpe-core/src/lib.rs
	git add crates/rpe-core/src/lib.rs
	git commit -q -m 'core change'
)
check "core change skips coverage by default" 0 run_ci_command "$r" 'GH_TOKEN=fake CARGO_LLVM_COV_MISSING=1 bash scripts/ci-local.sh --base main test'
check_contains "core change default runs parallel uninstrumented runner" "$r/test-calls.log" "run_cov_tests --no-coverage"
check_not_contains "core change default skips instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"
check_not_contains "core change default skips diff_cover" "$r/test-calls.log" "diff_cover"

# --coverage enables LLVM coverage + diff-cover on a covered crate change.
rm -f "$r/test-calls.log"
check "core change with --coverage runs coverage" 0 run_ci_command "$r" 'GH_TOKEN=fake bash scripts/ci-local.sh --coverage --base main test'
check_contains "core change --coverage runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"
check_contains "core change --coverage runs diff_cover" "$r/test-calls.log" "diff_cover"

# RPE_DIFF_COVERAGE_REQUIRED=1 restores diff-scoped coverage on covered crate changes.
rm -f "$r/test-calls.log"
check "diff coverage required runs instrumentation on core change" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_DIFF_COVERAGE_REQUIRED=1 bash scripts/ci-local.sh --base main test'
check_contains "required runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"
check_contains "required runs diff_cover" "$r/test-calls.log" "diff_cover"

# Unstaged working-tree edit in a covered crate triggers coverage when RPE_DIFF_COVERAGE_REQUIRED=1.
r="$tmp/repo-diff-cov-dirty"
new_repo "$r"
printf 'pub fn dirty() {}\n' >> "$r/crates/rpe-core/src/lib.rs"
check "unstaged core edit triggers coverage when required" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_DIFF_COVERAGE_REQUIRED=1 bash scripts/ci-local.sh --base main test'
check_contains "unstaged core runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"

# Untracked new .rs file in a covered crate triggers coverage when RPE_DIFF_COVERAGE_REQUIRED=1.
r="$tmp/repo-diff-cov-untracked"
new_repo "$r"
printf 'pub fn untracked() {}\n' > "$r/crates/rpe-catalog/src/new_mod.rs"
check "untracked catalog file triggers coverage when required" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_DIFF_COVERAGE_REQUIRED=1 bash scripts/ci-local.sh --base main test'
check_contains "untracked catalog runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"

# Changing coverage harness files triggers coverage when RPE_DIFF_COVERAGE_REQUIRED=1.
r="$tmp/repo-diff-cov-infra"
new_repo "$r"
(
	cd "$r"
	printf '# comment\n' >> scripts/ci/jobs/test.sh
	git add scripts/ci/jobs/test.sh
	git commit -q -m 'touch test.sh'
)
check "test.sh change triggers coverage when required" 0 run_ci_command "$r" 'GH_TOKEN=fake RPE_DIFF_COVERAGE_REQUIRED=1 bash scripts/ci-local.sh --base main test'
check_contains "test.sh change runs instrumented runner" "$r/test-calls.log" "run_cov_tests --with-coverage"

# Sourcing lib.sh without dirname on PATH must still resolve RPE_REPO_ROOT.
check "lib.sh sources without dirname on PATH" 0 bash -c '
	empty_bin="$1"
	lib_path="$2"
	expected_root="$3"
	mkdir -p "$empty_bin"
	PATH="$empty_bin" source "$lib_path"
	[[ "$RPE_REPO_ROOT" == "$expected_root" ]]
' _ "$tmp/empty-bin" "$repo_root/scripts/ci/lib.sh" "$repo_root"

# lib.sh leaves RUSTFLAGS alone, or cargo rebuilds every dependency.
check "lib.sh leaves RUSTFLAGS unchanged" 0 bash -c '
	lib_path="$1"
	export RUSTFLAGS="-C link-self-contained=yes"
	source "$lib_path"
	[[ "$RUSTFLAGS" == "-C link-self-contained=yes" ]]
' _ "$repo_root/scripts/ci/lib.sh"

# Warnings still fail lint, through clippy's own arguments.
r="$tmp/repo-deny-warnings"
new_repo "$r"
check "lint passes" 0 run_ci_command "$r" 'bash scripts/ci-local.sh lint'
check_contains "lint denies warnings" "$r/test-calls.log" "cargo clippy --workspace --all-targets -- -D warnings"

# A gate-only run compiles nothing, so it takes no CPU claim; other jobs do.
printf 'body\n' >"$r/body.md"
check "gate alone passes" 0 run_ci_command "$r" 'bash scripts/ci-local.sh --base main --pr-body-file body.md gate'
check_not_contains "gate alone takes no claim" "$tmp/err" "[cpu]"
check "fmt passes" 0 run_ci_command "$r" 'rm -f test-calls.log; bash scripts/ci-local.sh fmt'
check_contains "fmt checks formatting" "$tmp/out" "cargo fmt"
check_not_contains "fmt takes no claim" "$tmp/err" "[cpu]"
if grep -q clippy "$r/test-calls.log" 2>/dev/null; then
	failures+=("fmt ran clippy")
fi
check "fmt fails on bad formatting" 1 run_ci_command "$r" 'CARGO_FMT_STATUS=1 bash scripts/ci-local.sh fmt'
check_contains "fmt failure summary" "$tmp/err" "FAILED jobs: fmt"
check "gate with lint passes" 0 run_ci_command "$r" 'bash scripts/ci-local.sh --base main --pr-body-file body.md gate lint'
check_contains "gate with lint claims" "$tmp/err" "[cpu]"

if [[ ${#failures[@]} -gt 0 ]]; then
	printf 'FAILED:\n' >&2
	printf '  - %s\n' "${failures[@]}" >&2
	exit 1
fi
printf 'all ci-local tests passed\n'
