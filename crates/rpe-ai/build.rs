use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let source = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("src/coreml_bridge.swift");
    let archive = out.join("librpe_coreml_bridge.a");
    let module_cache = out.join("swift-module-cache");
    let status = Command::new("swiftc")
        .args([
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-module-cache-path",
        ])
        .arg(&module_cache)
        .arg("-framework")
        .arg("CoreML")
        .arg("-framework")
        .arg("Foundation")
        .arg(&source)
        .arg("-o")
        .arg(&archive)
        .status()
        .expect("failed to invoke swiftc for Core ML bridge");
    assert!(status.success(), "swiftc failed to build Core ML bridge");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=rpe_coreml_bridge");
    println!("cargo:rustc-link-lib=framework=CoreML");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rerun-if-changed={}", source.display());
}
