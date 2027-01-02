//! Desktop discovery of the keybindings config path.
use crate::keymap::{Keymap, LoadReport};
use std::path::PathBuf;

pub(crate) fn load() -> Keymap {
    load_report().keymap
}

pub(crate) fn load_report() -> LoadReport {
    Keymap::load_report_from_path(config_path())
}

pub(crate) fn save(keymap: &Keymap) -> Result<PathBuf, String> {
    let path = config_path().ok_or_else(|| "No config directory is available".to_string())?;
    keymap.save_to_path(&path)?;
    Ok(path)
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
