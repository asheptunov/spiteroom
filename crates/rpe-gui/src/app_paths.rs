//! Per-user filesystem locations for Spiteroom GUI state.
//!
//! These directories are named for the product, not the crates. Builds before
//! the rename stored everything under the old working name, so
//! [`migrate_legacy_dir`] moves such a directory across on first launch --
//! otherwise an upgrade would silently present an empty catalog.

use std::{ffi::OsString, path::Path, path::PathBuf};

#[cfg(any(target_os = "windows", target_os = "macos"))]
const APP_DIR: &str = rpe_core::brand::APP_DIR;
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const UNIX_APP_DIR: &str = rpe_core::brand::UNIX_APP_DIR;

/// Pre-rename directory names, checked in order to migrate away from them.
#[cfg(any(target_os = "windows", target_os = "macos"))]
const LEGACY_APP_DIRS: &[&str] = rpe_core::brand::LEGACY_APP_DIRS;
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const LEGACY_UNIX_APP_DIRS: &[&str] = rpe_core::brand::LEGACY_UNIX_APP_DIRS;

/// Tests get a throwaway folder per thread. The app builds, loads and saves
/// through these paths, so a test run must never see a real profile.
#[cfg(test)]
pub fn data_dir() -> PathBuf {
    scratch().join("local")
}

#[cfg(test)]
pub fn config_dir() -> Option<PathBuf> {
    Some(scratch().join("roaming"))
}

#[cfg(test)]
fn scratch() -> PathBuf {
    thread_local! {
        static DIR: tempfile::TempDir = tempfile::tempdir().expect("a temporary folder");
    }
    DIR.with(|dir| dir.path().to_owned())
}

/// Where AI Denoise keeps its model.
pub fn denoise_models_dir() -> PathBuf {
    if cfg!(test) {
        data_dir().join("models")
    } else {
        rpe_ai::denoise_store::models_dir()
    }
}

#[cfg(not(test))]
pub fn data_dir() -> PathBuf {
    data_dir_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
    )
}

#[cfg(not(test))]
pub fn config_dir() -> Option<PathBuf> {
    config_dir_from(
        std::env::var_os("APPDATA"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn catalog_path() -> PathBuf {
    data_dir().join("catalog.rpedb")
}

#[allow(unused_variables)]
pub fn data_dir_from(
    local_app_data: Option<OsString>,
    xdg_data_home: Option<OsString>,
    home: Option<OsString>,
) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(base) = local_app_data {
            return PathBuf::from(base).join(APP_DIR);
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_DIR);
        }
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(base) = xdg_data_home {
            return PathBuf::from(base).join(UNIX_APP_DIR);
        }
        if let Some(home) = home {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join(UNIX_APP_DIR);
        }
    }

    PathBuf::from(".")
}

/// All pre-rename data directories for the same inputs, ordered newest-first.
#[allow(unused_variables)]
pub fn legacy_data_dirs_from(
    local_app_data: Option<OsString>,
    xdg_data_home: Option<OsString>,
    home: Option<OsString>,
) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        local_app_data
            .map(|base| {
                let base = PathBuf::from(base);
                LEGACY_APP_DIRS.iter().map(|d| base.join(d)).collect()
            })
            .unwrap_or_default()
    }

    #[cfg(target_os = "macos")]
    {
        home.map(|home| {
            let base = PathBuf::from(home)
                .join("Library")
                .join("Application Support");
            LEGACY_APP_DIRS.iter().map(|d| base.join(d)).collect()
        })
        .unwrap_or_default()
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let base = if let Some(base) = xdg_data_home {
            Some(PathBuf::from(base))
        } else {
            home.map(|home| PathBuf::from(home).join(".local").join("share"))
        };
        base.map(|base| LEGACY_UNIX_APP_DIRS.iter().map(|d| base.join(d)).collect())
            .unwrap_or_default()
    }
}

/// Move a pre-rename directory to its new home, once.
///
/// Deliberately conservative: it acts only when the old directory exists and
/// the new one does not, so it can never merge two states or overwrite current
/// data. A failed rename is reported to the caller rather than being fatal --
/// the app still starts, just with a fresh catalog, which beats refusing to
/// launch. Returns whether anything moved.
pub fn migrate_legacy_dir(legacy: &Path, current: &Path) -> std::io::Result<bool> {
    if !legacy.is_dir() || current.exists() {
        return Ok(false);
    }
    if let Some(parent) = current.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(legacy, current)?;
    Ok(true)
}

/// Move pre-rename per-user state to the current directory, once.
///
/// **Must run before anything creates the current directory** -- including
/// logging, which would otherwise make `current` exist and turn this into a
/// no-op, stranding the user's catalog under the old name. That is why this
/// returns its outcome instead of logging: the caller runs it first and
/// reports afterwards, once a log sink exists.
///
/// Best effort by design: a failure is reported and ignored, because starting
/// with an empty catalog beats refusing to launch. See [`migrate_legacy_dir`]
/// for why it cannot clobber live data.
pub fn migrate_legacy_app_dir() -> Option<String> {
    let candidates = legacy_data_dirs_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
    );
    let current = data_dir();
    for legacy in candidates {
        match migrate_legacy_dir(&legacy, &current) {
            Ok(true) => {
                return Some(format!(
                    "migrated existing data from {} to {}",
                    legacy.display(),
                    current.display()
                ))
            }
            Ok(false) => continue,
            Err(e) => {
                return Some(format!(
                    "could not migrate existing data from {}: {e}",
                    legacy.display()
                ))
            }
        }
    }
    None
}

#[allow(unused_variables)]
pub fn config_dir_from(
    app_data: Option<OsString>,
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        app_data.map(PathBuf::from).map(|p| p.join(APP_DIR))
    }

    #[cfg(target_os = "macos")]
    {
        home.map(PathBuf::from)
            .map(|p| p.join("Library").join("Application Support").join(APP_DIR))
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(base) = xdg_config_home {
            Some(PathBuf::from(base).join(UNIX_APP_DIR))
        } else {
            home.map(PathBuf::from)
                .map(|p| p.join(".config").join(UNIX_APP_DIR))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test runs once wrote a light theme and a made-up skipped version, which
    /// hides every update notice, into the developer's own profile.
    #[test]
    fn tests_never_use_the_real_profile() {
        let env = std::env::var_os;
        let home = || env("HOME");
        let real = [
            Some(data_dir_from(
                env("LOCALAPPDATA"),
                env("XDG_DATA_HOME"),
                home(),
            )),
            config_dir_from(env("APPDATA"), env("XDG_CONFIG_HOME"), home()),
        ];
        let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
        let app = crate::RpeApp::new(catalog);
        app.settings_flow.persist().unwrap();
        app.update_flow.state.save().unwrap();
        for path in [
            app.settings_flow.settings_path.clone().unwrap(),
            app.catalog_flow.preferences_path.clone().unwrap(),
            data_dir().join("update_state.json"),
            denoise_models_dir(),
            logs_dir(),
            catalog_path(),
        ] {
            assert!(path.starts_with(scratch()), "{}", path.display());
            for real in real.iter().flatten() {
                assert!(!path.starts_with(real), "{}", path.display());
            }
        }
        assert!(data_dir().join("update_state.json").exists());
        assert!(config_dir().unwrap().join("settings.json").exists());
        // Nor may an update check that a test starts by accident leave the PC.
        assert!(app.update_flow.feed_base_url.is_some());
        let other = std::thread::spawn(data_dir).join().unwrap();
        assert_ne!(other, data_dir(), "tests do not share a profile");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_data_uses_local_app_data() {
        let path = data_dir_from(
            Some(OsString::from(r"C:\Users\me\AppData\Local")),
            None,
            None,
        );
        assert_eq!(path, PathBuf::from(r"C:\Users\me\AppData\Local\Spiteroom"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_config_uses_roaming_app_data() {
        let path = config_dir_from(
            Some(OsString::from(r"C:\Users\me\AppData\Roaming")),
            None,
            None,
        );
        assert_eq!(
            path,
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming\Spiteroom"))
        );
    }

    /// The whole point of the rename: no user-visible path says the old name.
    #[cfg(target_os = "windows")]
    #[test]
    fn current_paths_do_not_mention_the_internal_name() {
        let data = data_dir_from(
            Some(OsString::from(r"C:\Users\me\AppData\Local")),
            None,
            None,
        );
        assert!(!data.to_string_lossy().contains("RawPhotoEditor"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn legacy_dir_is_the_pre_rename_location() {
        let legacy = legacy_data_dirs_from(
            Some(OsString::from(r"C:\Users\me\AppData\Local")),
            None,
            None,
        );
        assert_eq!(
            legacy.first(),
            Some(&PathBuf::from(r"C:\Users\me\AppData\Local\RawPhotoEditor"))
        );
    }

    #[test]
    fn legacy_dirs_match_brand_manifest() {
        let dirs = legacy_data_dirs_from(
            Some(OsString::from("/local")),
            Some(OsString::from("/xdg")),
            Some(OsString::from("/home")),
        );
        assert!(!dirs.is_empty());
        assert!(dirs
            .iter()
            .any(|p| p.ends_with("RawPhotoEditor") || p.ends_with("raw-photo-editor")));
    }

    #[test]
    fn migration_moves_an_existing_legacy_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("RawPhotoEditor");
        let current = tmp.path().join("Spiteroom");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("catalog.rpedb"), b"catalog").unwrap();

        assert!(migrate_legacy_dir(&legacy, &current).unwrap());
        assert!(!legacy.exists());
        assert_eq!(
            std::fs::read(current.join("catalog.rpedb")).unwrap(),
            b"catalog"
        );
    }

    /// Never merge or clobber: an existing current directory wins outright.
    #[test]
    fn migration_leaves_current_data_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("RawPhotoEditor");
        let current = tmp.path().join("Spiteroom");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("catalog.rpedb"), b"old").unwrap();
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("catalog.rpedb"), b"new").unwrap();

        assert!(!migrate_legacy_dir(&legacy, &current).unwrap());
        assert_eq!(
            std::fs::read(current.join("catalog.rpedb")).unwrap(),
            b"new"
        );
        assert!(legacy.exists(), "legacy data should be left for the user");
    }

    #[test]
    fn migration_is_a_no_op_without_legacy_data() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("RawPhotoEditor");
        let current = tmp.path().join("Spiteroom");

        assert!(!migrate_legacy_dir(&legacy, &current).unwrap());
        assert!(!current.exists());
    }
}
