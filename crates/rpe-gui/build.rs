//! Emits `RPE_GIT_SHA` for the developer debug overlay. Best-effort: falls
//! back to "unknown" if git isn't available (e.g. a source tarball build).

use std::process::Command;

fn main() {
    let sha = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=RPE_GIT_SHA={sha}");
}
