//! Pinned optional NVIDIA runtime; the accepted FP16 graph travels with the Windows app.
use crate::{fetch, ModelSpec};
use std::path::{Path, PathBuf};

pub const GRAPH: ModelSpec = artifact(
    "scunet-fp16.onnx",
    "",
    40_307_256,
    "6ab5f92c932e1a7d8eed0a713fa3d5e6fa9145c6c51dd21d3f2d5e75e0d00161",
);
pub const PLUGIN: ModelSpec = artifact("tensorrt-rtx-0.4.2.zip", "https://github.com/NVIDIA/TensorRT-RTX-EP-ABI/releases/download/v0.4.2/TensorRT-RTX-EP-ABI-v0.4.2-cu13.zip", 104_668_430, "1dbc8f927c63bb9d3b885f51f1e3786f78308a2de2a1965d42bbba03383d3b6a");
pub const HOST: ModelSpec = artifact("onnxruntime-1.31.0.whl", "https://files.pythonhosted.org/packages/be/ed/b12cea136ccd7b03d924f46b8393faf7ceac21115c0c50e729faa248cf23/onnxruntime-1.31.0-cp312-cp312-win_amd64.whl", 14_888_841, "09d56445c1753e66e0912de69d3f0184016ad9a191dcd6925bf5dd570d2bfbe5");
pub const FILES: [ModelSpec; 6] = [
    artifact(
        "onnxruntime.dll",
        "",
        19_288_928,
        "aa7737cc5c987286f09f6f12304fa786ea697b11b4ca7ab59a027ff4ce343a9c",
    ),
    artifact(
        "onnxruntime_providers_shared.dll",
        "",
        21_856,
        "029af27204cff24103c5837a0eb507e4a31ef269116f400c6b25c5457ddc9a32",
    ),
    artifact(
        "onnxruntime_providers_nv_tensorrt_rtx.dll",
        "",
        2_324_080,
        "9366f22b67962d0494db3b6b76757464695a30e9ea941a72ec6b542716ab6d37",
    ),
    artifact(
        "tensorrt_rtx_1_6.dll",
        "",
        229_530_736,
        "77f050f7cec29fa03fa749964d01a69c815dc4f7f31e8cbaf311a2b9d24e52c8",
    ),
    artifact(
        "tensorrt_plugins.dll",
        "",
        48_753_264,
        "62431cb52b36bd84a33527297bbc221bfb969d74baf66f82c1f67a488f5df24d",
    ),
    artifact(
        "tensorrt_onnxparser_rtx_1_6.dll",
        "",
        2_306_672,
        "a13e8a21884275972a12b677e26444102d5a1e31c6bf98e1898833e6c7eb938d",
    ),
];
const fn artifact(
    name: &'static str,
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
) -> ModelSpec {
    ModelSpec {
        name,
        url,
        bytes,
        sha256,
        side: 512,
        mean: [0.0; 3],
        std: [1.0; 3],
    }
}
pub fn directory(models: &Path) -> PathBuf {
    models.join("rtx-0.4.2")
}
pub fn bundled_graph() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(GRAPH.name))
}
/// The graph beside the program, unless it is missing or damaged.
pub fn verified_graph() -> Option<PathBuf> {
    verified_graph_in(bundled_graph()?.parent()?)
}
fn verified_graph_in(dir: &Path) -> Option<PathBuf> {
    fetch::verify_model(&GRAPH, dir).ok()
}
pub fn eligible() -> bool {
    #[cfg(windows)]
    {
        // Driver presence only controls the offer. The isolated runtime validates device support.
        unsafe extern "system" {
            fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        }
        let mut buffer = [0u16; 32768];
        let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if n == 0 || n >= buffer.len() {
            return false;
        }
        let driver = PathBuf::from(String::from_utf16_lossy(&buffer[..n])).join("nvcuda.dll");
        driver.is_file()
            && bundled_graph()
                .and_then(|p| std::fs::metadata(p).ok())
                .is_some_and(|m| m.len() == GRAPH.bytes)
    }
    #[cfg(not(windows))]
    {
        false
    }
}
pub fn present(models: &Path) -> bool {
    FILES.iter().all(|spec| {
        std::fs::metadata(directory(models).join(spec.name)).is_ok_and(|m| m.len() == spec.bytes)
    })
}
pub fn verified(runtime: &Path, graph: &Path) -> Result<(), String> {
    for spec in FILES {
        fetch::verify_model(&spec, runtime).map_err(|e| e.to_string())?;
    }
    let parent = graph.parent().ok_or("invalid bundled graph path")?;
    if graph.file_name() != Some(std::ffi::OsStr::new(GRAPH.name)) {
        return Err("unexpected TensorRT graph name".into());
    }
    fetch::verify_model(&GRAPH, parent).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(windows)]
#[path = "rtx_install.rs"]
mod install;
#[cfg(windows)]
pub use install::download;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_damaged_bundled_graph_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        assert!(verified_graph_in(dir.path()).is_none());
        let damaged = vec![0; GRAPH.bytes as usize];
        std::fs::write(dir.path().join(GRAPH.name), damaged).unwrap();
        assert!(verified_graph_in(dir.path()).is_none());
    }
}
