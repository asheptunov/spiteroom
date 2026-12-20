//! Emits `RPE_GIT_SHA` for the developer debug overlay and release-binary
//! verification (see `scripts/check_git_sha.py`).
//!
//! Policy: resolving the SHA is best-effort in dev builds (falls back to
//! "unknown" with a `cargo:warning`, e.g. for a source tarball build without a
//! `.git` directory). Release builds (`PROFILE=release`) are fail-closed: if
//! the SHA can't be resolved, the build panics naming the escape hatch,
//! `RPE_ALLOW_UNKNOWN_GIT_SHA=1`, which tarball packaging sets explicitly.
//!
//! Freshness: when git succeeds, this emits `cargo:rerun-if-changed` for the
//! files that change when HEAD moves (worktree-aware HEAD path, the current
//! branch's ref file, and packed-refs, since the branch ref may live only in
//! the latter). On failure it emits no rerun-if directives at all, so cargo
//! falls back to its default of rerunning when any source file changes.

#[path = "build_kind.rs"]
mod build_kind;
use std::process::Command;

fn run_git(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn emit() {
    println!("cargo:rerun-if-env-changed=RPE_OFFICIAL_TAG");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_ACTIONS");
    println!("cargo:rerun-if-env-changed=GITHUB_EVENT_NAME");
    println!("cargo:rerun-if-env-changed=RPE_ALLOW_UNKNOWN_GIT_SHA");
    let sha = run_git(&["rev-parse", "HEAD"]);
    let kind = build_kind::classify(
        std::env::var("RPE_OFFICIAL_TAG").ok().as_deref(),
        env!("CARGO_PKG_VERSION"),
        std::env::var("PROFILE").as_deref() == Ok("release"),
        std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("GITHUB_EVENT_NAME").as_deref() == Ok("push"),
        sha.as_deref(),
        std::env::var("GITHUB_SHA").ok().as_deref(),
    )
    .expect("Invalid release provenance");
    println!("cargo:rustc-env=RPE_BUILD_KIND={kind}");

    if sha.is_some() {
        for path in rerun_paths() {
            println!("cargo:rerun-if-changed={path}");
        }
    } else {
        println!(
            "cargo:warning=RPE_GIT_SHA could not be determined: `git rev-parse HEAD` failed (not a git checkout, or git is unavailable)"
        );

        let is_release = std::env::var("PROFILE").as_deref() == Ok("release");
        let hatch_set = std::env::var("RPE_ALLOW_UNKNOWN_GIT_SHA")
            .map(|v| !v.is_empty())
            .unwrap_or(false);

        if is_release && !hatch_set {
            panic!(
                "release build cannot embed a real RPE_GIT_SHA (git resolution failed). \
                 This build will not pass scripts/check_git_sha.py and must not ship. \
                 If this is an intentional source-tarball build without git history, \
                 set RPE_ALLOW_UNKNOWN_GIT_SHA=1 to override."
            );
        }
    }

    let sha = sha.unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=RPE_GIT_SHA={sha}");
}

/// Paths whose changes should trigger a rebuild to keep `RPE_GIT_SHA` fresh.
/// Only called after `git rev-parse --short HEAD` has already succeeded.
fn rerun_paths() -> Vec<String> {
    let mut paths = Vec::new();

    if let Some(head_path) = run_git(&["rev-parse", "--git-path", "HEAD"]) {
        paths.push(head_path);
    }

    if let Some(branch) = run_git(&["symbolic-ref", "-q", "HEAD"]) {
        if let Some(branch_ref_path) = run_git(&["rev-parse", "--git-path", &branch]) {
            paths.push(branch_ref_path);
        }
    }

    if let Some(packed_refs_path) = run_git(&["rev-parse", "--git-path", "packed-refs"]) {
        paths.push(packed_refs_path);
    }

    paths
}
