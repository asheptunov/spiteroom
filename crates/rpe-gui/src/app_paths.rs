//! Per-user filesystem locations for RawPhotoEditor GUI state.

use std::{ffi::OsString, path::PathBuf};

#[cfg(any(target_os = "windows", target_os = "macos"))]
const APP_DIR: &str = "RawPhotoEditor";
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const UNIX_APP_DIR: &str = "raw-photo-editor";

pub fn data_dir() -> PathBuf {
    data_dir_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
    )
}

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

#[allow(unused_variables)]
pub fn config_dir_from(
    app_data: Option<OsString>,
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return app_data.map(PathBuf::from).map(|p| p.join(APP_DIR));
    }

    #[cfg(target_os = "macos")]
    {
        return home
            .map(PathBuf::from)
            .map(|p| p.join("Library").join("Application Support").join(APP_DIR));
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

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_data_uses_local_app_data() {
        let path = data_dir_from(
            Some(OsString::from(r"C:\Users\me\AppData\Local")),
            None,
            None,
        );
        assert_eq!(
            path,
            PathBuf::from(r"C:\Users\me\AppData\Local\RawPhotoEditor")
        );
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
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming\RawPhotoEditor"))
        );
    }
}
