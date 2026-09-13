//! Bounded structured capture written from the GUI panic hook.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppInfo, Architecture, PanicStoreError, Platform, UtcTimestamp};

const CAPTURE_VERSION: u8 = 1;
const MAX_MESSAGE_BYTES: usize = 8 * 1024;
const MAX_LOCATION_BYTES: usize = 1024;
const MAX_BACKTRACE_BYTES: usize = 96 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanicCapture {
    pub capture_version: u8,
    pub captured_at: UtcTimestamp,
    pub app: AppInfo,
    pub platform: Platform,
    pub architecture: Architecture,
    pub panic_message: String,
    pub location: String,
    pub backtrace: String,
}

impl PanicCapture {
    pub fn new(
        captured_at: DateTime<Utc>,
        app: AppInfo,
        platform: Platform,
        architecture: Architecture,
        panic_message: &str,
        location: &str,
        backtrace: &str,
    ) -> Self {
        Self {
            capture_version: CAPTURE_VERSION,
            captured_at: UtcTimestamp::from_datetime(captured_at),
            app,
            platform,
            architecture,
            panic_message: truncate_utf8(panic_message, MAX_MESSAGE_BYTES),
            location: truncate_utf8(location, MAX_LOCATION_BYTES),
            backtrace: truncate_utf8(backtrace, MAX_BACKTRACE_BYTES),
        }
    }

    pub(crate) fn is_supported(&self) -> bool {
        self.capture_version == CAPTURE_VERSION
            && self.app.build_sha.len() == 40
            && self
                .app
                .build_sha
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            && !self.app.version.trim().is_empty()
    }
}

pub fn current_platform() -> Platform {
    #[cfg(target_os = "windows")]
    return Platform::Windows;
    #[cfg(target_os = "macos")]
    return Platform::Macos;
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    return Platform::Linux;
}

pub fn current_architecture() -> Architecture {
    #[cfg(target_arch = "aarch64")]
    return Architecture::Aarch64;
    #[cfg(not(target_arch = "aarch64"))]
    return Architecture::X86_64;
}

pub fn write_panic_capture(
    log_dir: &Path,
    capture: &PanicCapture,
) -> Result<PathBuf, PanicStoreError> {
    fs::create_dir_all(log_dir).map_err(|source| PanicStoreError::Io {
        path: log_dir.to_path_buf(),
        source,
    })?;
    let path = log_dir.join(format!(
        "panic-{}-{}.json",
        Utc::now().timestamp_millis(),
        Uuid::new_v4()
    ));
    let bytes = serde_json::to_vec_pretty(capture).map_err(PanicStoreError::Serialize)?;
    fs::write(&path, bytes).map_err(|source| PanicStoreError::Io {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut boundary = max_bytes;
    while !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value[..boundary].to_owned()
}
