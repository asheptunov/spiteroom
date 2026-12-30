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
    let app_dir = env!("RPE_BRAND_APP_DIR");
    if windows {
        local
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(app_dir)
            .join("models")
    } else {
        home.map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support")
            .join(app_dir)
            .join("models")
    }
}
// Bundled files are read-only. User downloads and the optional runtime
// always stay in the per-user models directory.
fn bundle_at(exe: &Path, mac: bool) -> Option<PathBuf> {
    let parent = exe.parent()?;
    if mac {
        if !parent.ends_with("MacOS") {
            return None;
        }
        Some(parent.parent()?.join("Resources"))
    } else {
        Some(parent.to_owned())
    }
}
fn bundle() -> Option<PathBuf> {
    bundle_at(&std::env::current_exe().ok()?, cfg!(target_os = "macos"))
}
pub fn present(dir: &Path) -> bool {
    pair(dir) || bundle().is_some_and(|p| pair(&p))
}
fn pair(dir: &Path) -> bool {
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
    if let Some(p) = bundle() {
        paths.extend([GRAPH, WEIGHTS].map(|s| p.join(s.name)));
    }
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
    verified_in(dir, bundle().as_deref())
}
fn verified_in(dir: &Path, bundled: Option<&Path>) -> Result<PathBuf, FetchError> {
    verify_pair(dir).or_else(|error| match bundled.filter(|p| pair(p)) {
        Some(p) => verify_pair(p),
        None => Err(error),
    })
}
fn verify_pair(dir: &Path) -> Result<PathBuf, FetchError> {
    fetch::verify_model(&WEIGHTS, dir)?;
    fetch::verify_model(&GRAPH, dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denoise_bundle_is_a_complete_verified_pair_separate_from_downloads() {
        assert_eq!(
            bundle_at(Path::new("app/rpe-gui.exe"), false),
            Some("app".into())
        );
        assert_eq!(
            bundle_at(Path::new("app/Contents/MacOS/rpe-gui"), true),
            Some("app/Contents/Resources".into())
        );
        assert_eq!(bundle_at(Path::new("build/rpe-gui"), true), None);
        let local = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        std::fs::write(install.path().join(GRAPH.name), b"bad").unwrap();
        std::fs::write(local.path().join(WEIGHTS.name), b"bad").unwrap();
        assert!(!pair(install.path()));
        assert!(verified_in(local.path(), Some(install.path())).is_err());
        std::fs::write(install.path().join(WEIGHTS.name), b"bad").unwrap();
        assert!(pair(install.path()));
        assert!(verified_in(local.path(), Some(install.path())).is_err());
        assert!(!local.path().join(GRAPH.name).exists());
    }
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
    fn model_locations_follow_brand_app_dir() {
        let dir = env!("RPE_BRAND_APP_DIR");
        assert_eq!(
            models_dir_from(Some("C:/Local".into()), None, true),
            PathBuf::from("C:/Local").join(dir).join("models")
        );
        assert_eq!(
            models_dir_from(None, Some("/Users/photo".into()), false),
            PathBuf::from("/Users/photo/Library/Application Support")
                .join(dir)
                .join("models")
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
