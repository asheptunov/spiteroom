//! Shared GUI/CLI locations and integrity checks for the two-file model.
use crate::{
    denoise::{GRAPH, WEIGHTS},
    fetch::{self, FetchError},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub fn models_dir() -> PathBuf {
    models_dir_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("HOME"),
        cfg!(target_os = "windows"),
    )
}
pub fn models_dir_from(local: Option<OsString>, home: Option<OsString>, windows: bool) -> PathBuf {
    if windows {
        local
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Spiteroom/models")
    } else {
        home.map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/Spiteroom/models")
    }
}
pub fn present(dir: &Path) -> bool {
    [GRAPH, WEIGHTS].iter().all(|s| fetch::is_fetched(s, dir))
}
pub fn download_bytes() -> u64 {
    GRAPH.bytes
        + WEIGHTS.bytes
        + if crate::rtx_store::eligible() {
            crate::rtx_store::HOST.bytes + crate::rtx_store::PLUGIN.bytes
        } else {
            0
        }
}
pub fn stamp(dir: &Path) -> Vec<(u64, Option<std::time::SystemTime>)> {
    let mut paths: Vec<_> = [GRAPH, WEIGHTS].iter().map(|s| dir.join(s.name)).collect();
    paths.extend(
        crate::rtx_store::FILES
            .iter()
            .map(|s| crate::rtx_store::directory(dir).join(s.name)),
    );
    paths.extend(crate::rtx_store::bundled_graph());
    paths
        .into_iter()
        .filter_map(|p| {
            std::fs::metadata(p)
                .ok()
                .map(|m| (m.len(), m.modified().ok()))
        })
        .collect()
}
pub fn verified(dir: &Path) -> Result<PathBuf, FetchError> {
    fetch::verify_model(&WEIGHTS, dir)?;
    fetch::verify_model(&GRAPH, dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_model_locations_match_each_platform_contract() {
        assert_eq!(
            models_dir_from(Some("C:/Local".into()), None, true),
            PathBuf::from("C:/Local/Spiteroom/models")
        );
        assert_eq!(
            models_dir_from(None, Some("/Users/photo".into()), false),
            PathBuf::from("/Users/photo/Library/Application Support/Spiteroom/models")
        );
    }
    #[test]
    fn corrupt_or_partial_install_is_never_ready_for_inference() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(GRAPH.name), b"bad").unwrap();
        assert!(!present(dir.path()));
        std::fs::write(dir.path().join(WEIGHTS.name), b"bad").unwrap();
        assert!(present(dir.path()));
        assert!(verified(dir.path()).is_err());
    }
}
