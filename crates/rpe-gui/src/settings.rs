//! General GUI settings persistence.
//!
//! Two files, split the way `docs/RELEASING.md` documents installed app data:
//!
//! - [`Settings`] (`settings.json`) lives in roaming `app_paths::config_dir()`,
//!   next to `keybindings.txt` — user preferences that should follow a roaming
//!   profile (auto-check-for-updates, update channel).
//! - [`UpdateState`] (`update_state.json`) lives in local `app_paths::data_dir()`,
//!   next to the catalog and logs — machine-local state (last update check,
//!   a dismissed/skipped version) that shouldn't roam with the profile.
//!
//! Both follow the same load/save shape as [`crate::keymap::Keymap`]: a
//! missing file degrades silently to defaults (first-run experience), a
//! corrupt file also degrades to defaults (no panic, no user-visible error on
//! load), and a failed *save* returns a `Result` the caller surfaces to the
//! user the same way keybinding save failures are surfaced.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const SETTINGS_FILE: &str = "settings.json";
const UPDATE_STATE_FILE: &str = "update_state.json";

/// Update channel. Only `Stable` exists today; this is a GUI-local
/// placeholder, not the `rpe-update` crate's `Channel` (that crate lands in a
/// separate, unmerged lane — see #178). Kept minimal on purpose: the settings
/// UI shows the channel read-only until a second variant actually exists.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Channel {
    #[default]
    Stable,
}

impl Channel {
    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "Stable",
        }
    }
}

/// Roaming user preferences (`settings.json` in `app_paths::config_dir()`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub auto_check_updates: bool,
    pub channel: Channel,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_check_updates: true,
            channel: Channel::default(),
        }
    }
}

impl Settings {
    /// Loads `settings.json` from the roaming config directory. Missing or
    /// corrupt files degrade silently to [`Settings::default`] — same posture
    /// as a first run, no user-visible error.
    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        load_from_path(&path).unwrap_or_default()
    }

    /// Serializes and writes `settings.json` to the roaming config directory,
    /// atomically (temp file + rename, same as [`crate::keymap::Keymap`]).
    pub fn save(&self) -> Result<PathBuf, String> {
        let path = settings_path().ok_or_else(|| "No config directory is available".to_string())?;
        self.save_to_path(&path)?;
        Ok(path)
    }

    fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_replaceable(path, &text)
    }
}

/// Local, machine-specific update-check state (`update_state.json` in
/// `app_paths::data_dir()`) — separate from [`Settings`] because it isn't a
/// user preference and shouldn't roam. Not called from the app yet: #180
/// (manual check) and #181 (auto-check) are the first real callers of
/// `load`/`save`; the persistence layer lands here first, proven by tests,
/// so those subtasks only need to wire it up.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// RFC 3339 timestamp of the last successful update check, if any.
    pub last_check: Option<String>,
    /// A version the user explicitly dismissed/skipped, so later checks don't
    /// re-prompt for it.
    pub skipped_version: Option<String>,
}

#[allow(dead_code)] // first callers land in #180/#181; see struct doc above.
impl UpdateState {
    /// Loads `update_state.json` from the local data directory. Missing or
    /// corrupt files degrade silently to [`UpdateState::default`].
    pub fn load() -> Self {
        let path = update_state_path();
        load_from_path(&path).unwrap_or_default()
    }

    /// Serializes and writes `update_state.json` to the local data directory,
    /// atomically.
    pub fn save(&self) -> Result<PathBuf, String> {
        let path = update_state_path();
        self.save_to_path(&path)?;
        Ok(path)
    }

    fn save_to_path(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_replaceable(path, &text)
    }
}

fn load_from_path<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn settings_path() -> Option<PathBuf> {
    crate::app_paths::config_dir().map(|dir| dir.join(SETTINGS_FILE))
}

fn update_state_path() -> PathBuf {
    crate::app_paths::data_dir().join(UPDATE_STATE_FILE)
}

/// Write via temp file + rename, matching [`crate::keymap`]'s
/// `write_replaceable`: avoids readers ever observing a half-written file.
/// Unlike the keymap writer, no `.bak` is kept — settings/update-state are
/// small, low-stakes, and regenerated from defaults on any read failure, so a
/// backup copy isn't worth the extra I/O.
fn write_replaceable(path: &Path, text: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;

    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    if let Ok(file) = std::fs::File::open(&tmp) {
        let _ = file.sync_all();
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("{} -> {}: {e}", tmp.display(), path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("does-not-exist").join(SETTINGS_FILE);
        assert_eq!(load_from_path::<Settings>(&path), None);
        assert!(Settings::default().auto_check_updates);
        assert_eq!(Settings::default().channel, Channel::Stable);
    }

    #[test]
    fn settings_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(SETTINGS_FILE);
        let settings = Settings {
            auto_check_updates: false,
            channel: Channel::Stable,
        };
        settings.save_to_path(&path).unwrap();
        assert!(path.is_file());
        assert!(!path.with_extension("tmp").exists());

        let loaded: Settings = load_from_path(&path).expect("round-tripped settings must parse");
        assert_eq!(loaded, settings);
    }

    #[test]
    fn settings_corrupt_file_recovers_to_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(SETTINGS_FILE);
        std::fs::write(&path, "not valid json").unwrap();
        assert_eq!(load_from_path::<Settings>(&path), None, "must not panic");
    }

    #[test]
    fn settings_missing_fields_fill_in_defaults() {
        // A settings.json written by an older/partial version of the app (or
        // hand-edited) should still load, with unknown-missing fields
        // defaulting rather than failing the whole file.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(SETTINGS_FILE);
        std::fs::write(&path, "{}").unwrap();
        let loaded: Settings = load_from_path(&path).expect("empty object must still parse");
        assert_eq!(loaded, Settings::default());
    }

    #[test]
    fn update_state_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(UPDATE_STATE_FILE);
        let state = UpdateState {
            last_check: Some("2026-07-13T00:00:00Z".into()),
            skipped_version: Some("1.2.3".into()),
        };
        state.save_to_path(&path).unwrap();

        let loaded: UpdateState =
            load_from_path(&path).expect("round-tripped update state must parse");
        assert_eq!(loaded, state);
    }

    #[test]
    fn update_state_defaults_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nope").join(UPDATE_STATE_FILE);
        assert_eq!(load_from_path::<UpdateState>(&path), None);
        let default = UpdateState::default();
        assert_eq!(default.last_check, None);
        assert_eq!(default.skipped_version, None);
    }

    #[test]
    fn update_state_corrupt_file_recovers_to_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(UPDATE_STATE_FILE);
        std::fs::write(&path, "{ garbage").unwrap();
        assert_eq!(load_from_path::<UpdateState>(&path), None, "must not panic");
    }
}
