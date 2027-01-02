//! Desktop discovery of the keybindings config path.
use crate::keymap::{Keymap, LoadReport};
use std::path::PathBuf;

impl Keymap {
    pub fn load() -> Self {
        Self::load_report().keymap
    }

    pub fn load_report() -> LoadReport {
        Self::load_report_from_path(config_path())
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = config_path().ok_or_else(|| "No config directory is available".to_string())?;
        self.save_to_path(&path)?;
        Ok(path)
    }
}

fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RPE_KEYBINDINGS") {
        return Some(PathBuf::from(path));
    }
    let dir = if let Some(dir) = std::env::var_os("RPE_CONFIG_DIR") {
        PathBuf::from(dir)
    } else {
        crate::app_paths::config_dir()?
    };
    Some(dir.join("keybindings.txt"))
}
