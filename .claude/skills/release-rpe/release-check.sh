#!/usr/bin/env bash
#
# Preflight and verification for a RawPhotoEditor release.
#
# Usage:
#   release-check.sh --version X.Y.Z [--verify-mirror]
#
# Default (preflight): read-only. Checks auth, platform toolchain, repo
# metadata, the tag, and reports current GitHub/GitLab release state. Run this
# BEFORE a build so a missing credential costs seconds, not a build cycle.
#
# --verify-mirror: additionally verifies the public GitLab mirror serves every
# asset unauthenticated with sizes matching GitHub, and that the update feed
# reports this version first. Run this AFTER finalizing.
#
# Exits 0 if all checks pass, 1 if any FAILed. Never mutates anything.
set -uo pipefail

GITHUB_REPO="asheptunov/raw-photo-editor"
GITLAB_REPO="asheptunov/spiteroom-releases"
GITLAB_PROJECT_ID="84483823"

version=""
verify_mirror=0

while [[ $# -gt 0 ]]; do
	case "$1" in
	--version)
		version="${2:-}"
		shift 2
		;;
	--verify-mirror)
		verify_mirror=1
		shift
		;;
	-h | --help)
		# Print the header comment block: skip the shebang, stop at the first
		# non-comment line, so edits above don't silently truncate the help.
		sed -n '2,${/^#/!q;s/^# \{0,1\}//;p;}' "$0"
		exit 0
		;;
	*)
		echo "unknown argument: $1" >&2
		exit 2
		;;
	esac
done

if [[ -z "$version" ]]; then
	echo "error: --version X.Y.Z is required" >&2
	exit 2
fi
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo "error: version must be X.Y.Z without a leading v; got '$version'" >&2
	exit 2
fi

tag="v$version"
failed=0

# Resolve a Python once, up front. Prefer the repo's own tested resolver
# (scripts/ci/python.sh) — it tries versioned names like python3.12 and enforces
# a >=3.8 floor, which the release scripts need. It is the dependency-free half
# of the CI helpers: no `set -e`, no env exports, no exit-on-error, so sourcing
# it is safe here. Fall back to a local probe so this script still works if run
# outside a checkout. Git Bash on Windows has no `python3`, and bare `python`
# there may be the Microsoft Store stub, which fails any real `-c` and is
# correctly rejected by both paths.
python_bin=""
_probe_root="$(git rev-parse --show-toplevel 2>/dev/null)"
if [[ -n "$_probe_root" && -r "$_probe_root/scripts/ci/python.sh" ]]; then
	# shellcheck source=/dev/null
	source "$_probe_root/scripts/ci/python.sh"
	python_bin="$(resolve_python 3 8 2>/dev/null || true)"
fi
if [[ -z "$python_bin" ]]; then
	for candidate in python3 python py; do
		if command -v "$candidate" >/dev/null 2>&1 &&
			"$candidate" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 8) else 1)' >/dev/null 2>&1; then
			python_bin="$candidate"
			break
		fi
	done
fi

pass() { printf '  PASS  %s\n' "$*"; }
warn() { printf '  WARN  %s\n' "$*"; }
info() { printf '  ..    %s\n' "$*"; }
fail() {
	printf '  FAIL  %s\n' "$*"
	failed=1
}
section() { printf '\n== %s\n' "$*"; }

printf 'RawPhotoEditor release check — %s\n' "$tag"

# ---------------------------------------------------------------- tools/auth
section "Tooling and authentication"

if command -v gh >/dev/null 2>&1; then
	if gh auth status >/dev/null 2>&1; then
		pass "gh installed and authenticated"
	else
		fail "gh is installed but not authenticated (run: gh auth login)"
	fi
else
	fail "gh not found on PATH"
fi

# glab is only strictly required to finalize, so a miss is a WARN at preflight
# but a FAIL when we are actually verifying the mirror.
glab_bin=""
if command -v glab >/dev/null 2>&1; then
	glab_bin="glab"
elif [[ -x "${LOCALAPPDATA:-}/Programs/glab/glab.exe" ]]; then
	glab_bin="$LOCALAPPDATA/Programs/glab/glab.exe"
fi

if [[ -n "$glab_bin" ]]; then
	if "$glab_bin" auth status >/dev/null 2>&1; then
		pass "glab authenticated ($glab_bin)"
	else
		fail "glab found but not authenticated (run: glab auth login) — required to mirror"
	fi
else
	if [[ $verify_mirror -eq 1 ]]; then
		fail "glab not found — required to publish the GitLab mirror"
	else
		warn "glab not found — needed only for 'finalize'. On Windows try %LOCALAPPDATA%\\Programs\\glab\\glab.exe"
	fi
fi

case "$(uname -s)" in
Darwin)
	for tool in lipo codesign hdiutil plutil; do
		if command -v "$tool" >/dev/null 2>&1; then
			pass "$tool present"
		else
			fail "$tool missing — install Xcode command-line tools (xcode-select --install)"
		fi
	done
	if rustup target list --installed 2>/dev/null | grep -q aarch64-apple-darwin; then
		pass "rust target aarch64-apple-darwin installed"
	else
		warn "rust target aarch64-apple-darwin not installed (rustup target add aarch64-apple-darwin)"
	fi
	info "macOS builds are arm64-only; do NOT build x86_64 (ort dropped Intel macOS)"
	;;
*)
	if command -v wix >/dev/null 2>&1; then
		pass "wix on PATH"
	elif [[ -x "/c/Program Files/WiX Toolset v7.0/bin/wix.exe" ]]; then
		pass "wix found at default install location"
	else
		warn "wix not found — needed to build the MSI (dotnet tool install --global wix --version 7.0.0)"
	fi
	;;
esac

# ------------------------------------------------------------ repo metadata
section "Repository metadata"

repo_root="$(git rev-parse --show-toplevel 2>/dev/null)"
if [[ -z "$repo_root" ]]; then
	fail "not inside a git repository"
else
	pass "repo root: $repo_root"

	if [[ "$(git -C "$repo_root" rev-parse --is-shallow-repository 2>/dev/null)" == "true" ]]; then
		fail "repository is SHALLOW — recover with: git fetch --unshallow"
	fi

	if [[ -z "$python_bin" ]]; then
		fail "no working python >= 3.8 found — needed for release metadata checks"
	else
		# Both scripts resolve release-notes/ and CHANGELOG.md relative to the
		# CURRENT DIRECTORY, not to their own location, so they must be run
		# from the repo root or they fail with a misleading "cannot read JSON".
		if (cd "$repo_root" && "$python_bin" scripts/release_notes.py check >/dev/null 2>&1); then
			pass "release_notes.py check"
		else
			fail "release_notes.py check failed — run 'python scripts/release_notes.py check' from the repo root for detail"
		fi

		# This also asserts Cargo.toml's [workspace.package] version == $version
		# (release_metadata.validate), so there is no separate version check
		# here — a hand-rolled TOML grep would be a third, weaker copy of it.
		if (cd "$repo_root" && "$python_bin" scripts/release_metadata.py --version "$version" >/dev/null 2>&1); then
			pass "release_metadata.py --version $version (workspace version + CHANGELOG section)"
		else
			meta_err="$(cd "$repo_root" && "$python_bin" scripts/release_metadata.py --version "$version" 2>&1 | tail -1 | tr -d '\r')"
			fail "release_metadata.py: ${meta_err:-check Cargo.toml version and the '## $version' CHANGELOG section}"
		fi
	fi

	if git -C "$repo_root" rev-parse "$tag^{commit}" >/dev/null 2>&1; then
		tag_sha="$(git -C "$repo_root" rev-parse "$tag^{commit}")"
		pass "tag $tag exists -> ${tag_sha:0:7}"
		if git -C "$repo_root" merge-base --is-ancestor "$tag_sha" origin/main 2>/dev/null; then
			pass "tag is an ancestor of origin/main"
		else
			warn "tag is not an ancestor of origin/main (fetch, or verify this is intended)"
		fi
	else
		warn "tag $tag does not exist locally yet (git fetch origin --tags, or create it)"
	fi
fi

# --------------------------------------------------------- github state
section "GitHub release state"

gh_json="$(gh release view "$tag" --repo "$GITHUB_REPO" \
	--json isDraft,isPrerelease,url,assets 2>/dev/null)"

gh_present=0
if [[ -n "$gh_json" ]]; then
	gh_present=1
	# One interpreter, three fields, read positionally — a process spawn costs
	# ~100ms on Windows, and this document was parsed three separate times
	# before. `tr -d '\r'` is load-bearing: python's stdout is text-mode on
	# Windows, so every line ends CRLF and `$( )` strips the newline but not
	# the CR, silently breaking exact comparisons like is_draft (cf. #336).
	{
		IFS= read -r is_draft
		IFS= read -r is_prerelease
		IFS= read -r gh_url
		IFS= read -r gh_assets
	} < <(printf '%s' "$gh_json" | "$python_bin" -c '
import json, sys
d = json.load(sys.stdin)
print(d["isDraft"])
print(d["isPrerelease"])
print(d["url"])
print(" ".join(a["name"] for a in d["assets"]))
' | tr -d '\r')

	if [[ "$is_draft" == "True" ]]; then
		info "release exists as a DRAFT — use 'join' to add this platform, or 'finalize' to publish"
	else
		info "release is PUBLISHED — only 'finalize' (mirror leg) should touch it"
		# A published release must not be flagged prerelease: GitLabReleaseFeed
		# skips prereleases, so installed clients would never see it.
		if [[ "$is_prerelease" == "True" ]]; then
			fail "release is marked PRERELEASE — clients skip prereleases; clear it before mirroring"
		else
			pass "not a prerelease"
		fi
	fi
	info "url: $gh_url"
	info "assets: ${gh_assets:-<none>}"

	for want in msi dmg SHA256SUMS; do
		if printf '%s' "$gh_assets" | grep -qi "$want"; then
			pass "has $want"
		else
			warn "no $want yet — that platform's leg is outstanding"
		fi
	done
else
	info "no GitHub release for $tag yet — this is a 'create' run"
fi

# --------------------------------------------------------- gitlab state
section "GitLab mirror state"

mirror_json="$(curl -sf "https://gitlab.com/api/v4/projects/$GITLAB_PROJECT_ID/releases/$tag" 2>/dev/null)"
if [[ -n "$mirror_json" ]]; then
	mirror_assets="$(printf '%s' "$mirror_json" | "$python_bin" -c \
		'import json,sys; print(" ".join(a["name"] for a in json.load(sys.stdin).get("assets",{}).get("links",[])))' | tr -d '\r')"
	info "mirror already has $tag — assets: ${mirror_assets:-<none>}"
	info "do NOT clobber an existing mirror release; reconcile instead"
else
	info "mirror does not have $tag yet"
fi

# --------------------------------------------------------- mirror verify
if [[ $verify_mirror -eq 1 ]]; then
	section "Public delivery verification (unauthenticated)"

	if [[ $gh_present -eq 0 ]]; then
		fail "cannot verify mirror: no GitHub release for $tag to compare against"
	else
		# Compare each GitHub asset against the mirror's public download URL.
		# Fed by process substitution, NOT a pipe: `cmd | while` would put the
		# loop in a subshell where `fail` could not set `failed`, which is why
		# this needs no marker file. Names/sizes come from GitHub's actual asset
		# list, so this never hardcodes an arch suffix.
		while read -r name size; do
			url="https://gitlab.com/$GITLAB_REPO/-/releases/$tag/downloads/$name"
			# -I is load-bearing: HEAD only. Dropping it would download the
			# full ~59MB MSI on every run. -L follows GitLab's redirect to
			# object storage, so take the LAST status and Content-Length.
			headers="$(curl -sIL "$url" 2>/dev/null)"
			status="$(printf '%s' "$headers" | grep -ciE '^HTTP/[0-9.]+ 200')"
			# HTTP headers are CRLF-terminated by protocol, hence this tr.
			got="$(printf '%s' "$headers" | grep -iE '^content-length' | tail -1 |
				tr -d '\r' | awk '{print $2}')"
			if [[ "$status" -ge 1 && "$got" == "$size" ]]; then
				pass "$name serves 200, $got bytes (matches GitHub)"
			else
				fail "$name — expected 200 and $size bytes, got status=${status:-none} length=${got:-none}"
			fi
		done < <(printf '%s' "$gh_json" | "$python_bin" -c \
			'import json,sys; [print(a["name"], a["size"]) for a in json.load(sys.stdin)["assets"]]' |
			tr -d '\r')

		# The feed query the client actually makes (explicit ordering, not the
		# API default) — rpe_update::GitLabReleaseFeed relies on this shape.
		latest="$(curl -sf "https://gitlab.com/api/v4/projects/$GITLAB_PROJECT_ID/releases?order_by=released_at&sort=desc&per_page=1" 2>/dev/null |
			"$python_bin" -c 'import json,sys; d=json.load(sys.stdin); print(d[0]["tag_name"] if d else "")' 2>/dev/null | tr -d '\r')"
		if [[ "$latest" == "$tag" ]]; then
			pass "update feed reports $tag as latest"
		else
			fail "update feed reports '${latest:-<empty>}' as latest, expected $tag"
		fi
	fi
fi

section "Result"
if [[ $failed -eq 0 ]]; then
	echo "  all checks passed"
	exit 0
fi
echo "  one or more checks FAILED — resolve before continuing"
exit 1
