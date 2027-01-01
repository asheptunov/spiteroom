mod app_icon;
#[path = "../brand_build.rs"]
mod brand_build;
#[path = "../build_info.rs"]
mod build_info;
fn main() {
    let brand = brand_build::emit();
    build_info::emit();
    app_icon::link(&brand);
    native_settings();
}

fn native_settings() {
    use std::{env, path::PathBuf, process::Command};
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native_settings.m");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS architecture"),
    };
    let deployment = env::var("MACOSX_DEPLOYMENT_TARGET")
        .unwrap_or_else(|_| if arch == "arm64" { "11.0" } else { "10.12" }.into());
    let object = dir.join("native_settings.o");
    assert!(Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "clang",
            "-arch",
            arch,
            "-fobjc-arc",
            "-c",
            "native_settings.m",
            "-o"
        ])
        .arg(&object)
        .arg(format!("-mmacosx-version-min={deployment}"))
        .status()
        .expect("launch macOS compiler")
        .success());
    assert!(Command::new("xcrun")
        .args(["--sdk", "macosx", "ar", "crs"])
        .arg(dir.join("librpe_native_settings.a"))
        .arg(object)
        .status()
        .expect("launch macOS archiver")
        .success());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=rpe_native_settings");
    println!("cargo:rustc-link-lib=framework=AppKit");
}
