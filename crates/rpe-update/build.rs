fn main() {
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
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            manifest_path().display()
        );
    }
}

fn manifest_path() -> std::path::PathBuf {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    std::path::Path::new(&dir).join("asinvoker.manifest")
}
