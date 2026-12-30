#[path = "../brand_build.rs"]
mod brand_build;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

fn main() {
    brand_build::emit();
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => build_coreml_bridge(),
        Ok("windows") => copy_onnx_runtime(),
        _ => {}
    }
}

/// Windows ships its own, older `onnxruntime.dll` in System32 and loads it
/// unless ours sits next to the program. `ort` does not copy a runtime that
/// comes from `ORT_LIB_LOCATION`, so do it here for programs, tests and examples.
fn copy_onnx_runtime() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ORT_LIB_LOCATION");
    let Some(runtime) = env::var_os("ORT_LIB_LOCATION") else {
        return;
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    // OUT_DIR is <profile>/build/<package>/out.
    let profile = out.ancestors().nth(3).expect("profile directory");
    let entries = fs::read_dir(&runtime)
        .unwrap_or_else(|e| panic!("Cannot read ORT_LIB_LOCATION {runtime:?}: {e}"));
    for source in entries.map(|entry| entry.expect("ORT_LIB_LOCATION entry").path()) {
        if source.extension().is_none_or(|ext| ext != "dll") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", source.display());
        for dir in [
            profile.to_path_buf(),
            profile.join("deps"),
            profile.join("examples"),
        ] {
            let target = dir.join(source.file_name().expect("DLL file name"));
            println!("cargo:rerun-if-changed={}", target.display());
            // A running program keeps its DLL locked. Warn, and let the next build
            // retry: cargo always runs the script again if a listed file is missing.
            if let Err(e) = copy_if_changed(&source, &target) {
                println!("cargo:warning=Cannot update {}: {e}", target.display());
                println!("cargo:rerun-if-changed={}", out.join("retry").display());
            }
        }
    }
}

/// Copying keeps the modification time, so equal size and time mean no change.
fn copy_if_changed(source: &Path, target: &Path) -> io::Result<()> {
    let from = fs::metadata(source)?;
    if let Ok(to) = fs::metadata(target) {
        if to.len() == from.len() && to.modified()? == from.modified()? {
            return Ok(());
        }
    }
    fs::create_dir_all(target.parent().expect("DLL directory"))?;
    fs::copy(source, target).map(|_| ())
}

fn build_coreml_bridge() {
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
