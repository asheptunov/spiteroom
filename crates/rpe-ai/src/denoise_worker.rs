//! Private native-worker entry point. Parent and worker communicate only through pipes.
#[cfg(windows)]
use std::io::Write;
use std::{io::Read, path::Path};
const MAGIC: &[u8; 8] = b"RPEDN002";
pub(crate) const VALUES: usize = 3 * 512 * 512;

/// Returns `None` for ordinary app startup. Worker mode must run before UI/log setup.
pub fn entry() -> Option<Result<(), String>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != "--rpe-denoise-worker") {
        return None;
    }
    Some(if args.len() == 3 {
        serve(Path::new(&args[1]), Path::new(&args[2]))
    } else {
        Err("invalid private denoise-worker arguments".into())
    })
}

#[cfg(windows)]
fn serve(directory: &Path, graph: &Path) -> Result<(), String> {
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // Native faults must be observable as EOF, never as a modal Windows error dialog.
    unsafe {
        SetErrorMode(0x0001 | 0x0002);
    }
    let mut sender = std::io::stdout().lock();
    let native = crate::rtx_store::verified(directory, graph)
        .and_then(|_| crate::rtx_native::Native::load(directory, graph));
    match &native {
        Ok(_) => write_status(&mut sender, None)?,
        Err(error) => {
            write_status(&mut sender, Some(error))?;
            return Err(error.clone());
        }
    }
    let native = native?;
    let mut receiver = std::io::stdin().lock();
    let mut bytes = vec![0u8; VALUES * 4];
    loop {
        // EOF before a new tile is normal shutdown; partial tiles are protocol errors.
        let first = receiver.read(&mut bytes[..1]).map_err(|e| e.to_string())?;
        if first == 0 {
            return Ok(());
        }
        receiver
            .read_exact(&mut bytes[1..])
            .map_err(|e| e.to_string())?;
        let mut values: Vec<_> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        if values.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite worker input".into());
        }
        let prediction = match native.infer(&mut values) {
            Ok(prediction) => {
                write_status(&mut sender, None)?;
                prediction
            }
            Err(error) => {
                write_status(&mut sender, Some(&error))?;
                return Err(error);
            }
        };
        for (slot, value) in bytes.chunks_exact_mut(4).zip(prediction) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        sender
            .write_all(&bytes)
            .and_then(|_| sender.flush())
            .map_err(|e| e.to_string())?;
    }
}
#[cfg(not(windows))]
fn serve(_: &Path, _: &Path) -> Result<(), String> {
    Err("TensorRT RTX worker is only supported on Windows".into())
}

#[cfg(windows)]
fn write_status(out: &mut impl Write, error: Option<&str>) -> Result<(), String> {
    let bytes = error.unwrap_or("").as_bytes();
    let bytes = &bytes[..bytes.len().min(16384)];
    out.write_all(MAGIC)
        .and_then(|_| out.write_all(&(bytes.len() as u32).to_le_bytes()))
        .and_then(|_| out.write_all(bytes))
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}

pub(crate) fn read_status(input: &mut impl Read) -> Result<(), String> {
    let mut magic = [0u8; 8];
    input
        .read_exact(&mut magic)
        .map_err(|e| format!("TensorRT worker stopped before its response: {e}"))?;
    if &magic != MAGIC {
        return Err("invalid denoise-worker handshake".into());
    }
    let mut size = [0u8; 4];
    input.read_exact(&mut size).map_err(|e| e.to_string())?;
    let count = u32::from_le_bytes(size) as usize;
    if count > 16384 {
        return Err("oversized denoise-worker error".into());
    }
    if count == 0 {
        return Ok(());
    }
    let mut error = vec![0; count];
    input.read_exact(&mut error).map_err(|e| e.to_string())?;
    Err(String::from_utf8_lossy(&error).into_owned())
}
