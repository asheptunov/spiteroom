use super::{directory, FILES, HOST, PLUGIN};
use crate::{fetch, ModelSpec};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

pub fn download(
    models: &Path,
    mut progress: impl FnMut(u64, u64),
    mut canceled: impl FnMut() -> bool,
) -> Result<(), String> {
    let dir = directory(models);
    let total = HOST.bytes + PLUGIN.bytes;
    let mut previous = 0;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(180)))
        .build()
        .into();
    for package in [HOST, PLUGIN] {
        if canceled() {
            return Err("denoise canceled".into());
        }
        let path = if let Ok(path) = fetch::verify_model(&package, &dir) {
            progress(previous + package.bytes, total);
            path
        } else {
            fetch::fetch_model_cancellable(
                &agent,
                &package,
                &dir,
                |p| progress(previous + p.downloaded, total),
                &mut canceled,
            )
            .map_err(|e| e.to_string())?
        };
        extract(&path, &dir, &mut canceled)?;
        previous += package.bytes;
    }
    for spec in FILES {
        fetch::verify_model(&spec, &dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn extract(
    path: &Path,
    destination: &Path,
    canceled: &mut impl FnMut() -> bool,
) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        if canceled() {
            return Err("denoise canceled".into());
        }
        let mut member = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = member
            .enclosed_name()
            .and_then(|p| p.file_name().map(|s| s.to_owned()))
        else {
            continue;
        };
        let spec = FILES.iter().find(|spec| name == spec.name);
        if let Some(spec) = spec {
            if member.size() != spec.bytes {
                return Err(format!("unexpected runtime size: {}", spec.name));
            }
            if fetch::verify_model(spec, destination).is_ok() {
                continue;
            }
            copy_verified(&mut member, destination, spec, canceled)?;
        } else {
            // Preserve vendor attribution without extracting arbitrary archive paths.
            let source = member.name().map_err(|e| e.to_string())?.into_owned();
            let target = if source.ends_with("TRT_RTX_README.txt") {
                Some("TensorRT-README.txt")
            } else if source.ends_with("TRT_RTX_Acknowledgements.txt") {
                Some("TensorRT-Acknowledgements.txt")
            } else if source == "LICENSE" {
                Some("TensorRT-Plugin-LICENSE.txt")
            } else if source.ends_with("onnxruntime/LICENSE") {
                Some("ONNX-LICENSE.txt")
            } else if source.ends_with("onnxruntime/ThirdPartyNotices.txt") {
                Some("ONNX-ThirdPartyNotices.txt")
            } else if source.ends_with("ThirdPartyNotices.txt") {
                Some("TensorRT-ThirdPartyNotices.txt")
            } else {
                None
            };
            if let Some(target) = target {
                if member.size() > 2 * 1024 * 1024 {
                    return Err("oversized runtime notice".into());
                }
                let mut text = Vec::new();
                member.read_to_end(&mut text).map_err(|e| e.to_string())?;
                fs::write(destination.join(target), text).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

fn copy_verified(
    input: &mut impl Read,
    destination: &Path,
    spec: &ModelSpec,
    canceled: &mut impl FnMut() -> bool,
) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nonce = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = destination.join(format!("{}.{}.{nonce}.part", spec.name, std::process::id()));
    // Failed creation never grants ownership of an existing temporary file.
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&part)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut buffer = [0u8; 65536];
        let mut written = 0u64;
        let mut digest = Sha256::new();
        loop {
            if canceled() {
                return Err("denoise canceled".into());
            }
            let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            written += count as u64;
            if written > spec.bytes {
                return Err("runtime file exceeds pinned size".into());
            }
            out.write_all(&buffer[..count]).map_err(|e| e.to_string())?;
            digest.update(&buffer[..count]);
        }
        out.sync_all().map_err(|e| e.to_string())?;
        drop(out);
        if written != spec.bytes || format!("{:x}", digest.finalize()) != spec.sha256 {
            return Err(format!("checksum mismatch for {}", spec.name));
        }
        fs::rename(&part, destination.join(spec.name)).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
#[path = "rtx_install_tests.rs"]
mod tests;
