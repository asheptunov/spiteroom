#[path = "../brand_build.rs"]
mod brand_build;

fn main() {
    brand_build::emit();
    // Windows' UAC "installer detection" heuristic elevates any binary whose
    // filename contains a keyword like "update" unless the exe carries an
    // explicit manifest with a requestedExecutionLevel. Without this, every
    // test binary cargo builds for this crate — named `rpe_update-<hash>.exe`
    // — fails to even launch locally with "the requested operation requires
    // elevation" (os error 740), since cargo's test harness runs it directly
    // rather than through an installer/updater flow. This embeds an
    // `asInvoker` manifest so the heuristic never triggers; it's a no-op on
    // non-Windows targets, and doesn't affect hosted CI (Linux-only).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=asinvoker.manifest");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            link_gnu_manifest();
            return;
        }
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            manifest_path().display()
        );
    }
}

// Both MinGW and GNU-LLVM link a COFF resource instead of accepting the
// MSVC /MANIFEST flags. WINDRES can point to a target-specific compiler.
fn link_gnu_manifest() {
    use std::{env, path::PathBuf, process::Command};

    println!("cargo:rerun-if-changed=asinvoker.rc");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let compiler = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let object =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("asinvoker.o");
    let status = Command::new(&compiler)
        .args(["-i", "asinvoker.rc", "-O", "coff", "-o"])
        .arg(&object)
        .status()
        .unwrap_or_else(|err| panic!("Cannot run {compiler:?} to compile asinvoker.rc: {err}"));
    assert!(
        status.success(),
        "{compiler:?} failed to compile asinvoker.rc ({status})"
    );
    println!("cargo:rustc-link-arg={}", object.display());
}

fn manifest_path() -> std::path::PathBuf {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    std::path::Path::new(&dir).join("asinvoker.manifest")
}
