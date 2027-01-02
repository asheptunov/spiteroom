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

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[path = "settings_appearance.rs"]
pub(crate) mod appearance;

const SETTINGS_FILE: &str = "settings.json";
const UPDATE_STATE_FILE: &str = "update_state.json";

/// Directory override for config-dir files, shared with the keymap
/// (`keymap::CONFIG_DIR_ENV`). When set, `settings.json` is read/written under
/// this directory instead of the OS config dir, so tests can persist settings
/// hermetically without touching the user's real profile.
const CONFIG_DIR_ENV: &str = "RPE_CONFIG_DIR";

/// How long an automatic check stays throttled after a successful one
/// (issue #181's "more than 24h ago" acceptance criterion).
pub const AUTO_CHECK_INTERVAL_HOURS: i64 = 24;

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

/// Both off by default: scrolling down or left goes to the next photo, and a
/// zoomed photo follows the fingers in the system's scrolling direction.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrollReverse {
    pub photos: bool,
    pub moving: bool,
}

/// Roaming user preferences (`settings.json` in `app_paths::config_dir()`).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ai_denoise_amount: f32,
    pub denoise_unused_gib: u32,
    pub auto_check_updates: bool,
    pub channel: Channel,
    /// Library folder-tree nodes the user has collapsed, keyed by folder path so
    /// the expand/collapse state survives restarts (#230). Unknown paths default
    /// to expanded, so a `BTreeSet` of the *collapsed* paths keeps the common
    /// case (nothing collapsed) empty; `BTreeSet` also gives stable, sorted JSON.
    pub collapsed_folders: BTreeSet<PathBuf>,
    /// Accessibility: pulse the Develop clipping overlay's opacity over time
    /// instead of showing it as a static tint, for users who find a moving
    /// warning easier to notice. Off by default (#102).
    pub clip_overlay_flash: bool,
    /// Which way scrolling over the photo goes (#755).
    pub scroll_reverse: ScrollReverse,
    /// Kept opaque so older builds can save unrelated changes without
    /// rewriting a newer gallery schema or dropping unknown properties.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub(crate) appearance: serde_json::Value,
    #[serde(flatten)]
    pub(crate) extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            denoise_unused_gib: 20,
            ai_denoise_amount: rpe_core::develop::AiDenoise::START_AMOUNT,
            auto_check_updates: true,
            channel: Channel::default(),
            collapsed_folders: BTreeSet::new(),
            clip_overlay_flash: false,
            scroll_reverse: ScrollReverse::default(),
            appearance: Default::default(),
            extra: Default::default(),
        }
    }
}

impl Settings {
    /// Loads `settings.json` from the roaming config directory. Missing or
    /// corrupt files degrade silently to [`Settings::default`] — same posture
    /// as a first run, no user-visible error.
    #[allow(dead_code)] // Retained public wrapper for the production config-dir API.
    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Loads settings from an explicit path. Missing or corrupt files use the
    /// same defaults as [`Settings::load`].
    pub(crate) fn load_from(path: &Path) -> Self {
        load_from_path(path).unwrap_or_default()
    }

    /// Serializes and writes `settings.json` to the roaming config directory,
    /// atomically (temp file + rename, same as [`crate::keymap::Keymap`]).
    #[allow(dead_code)] // Retained public wrapper for the production config-dir API.
    pub fn save(&self) -> Result<PathBuf, String> {
        let path = settings_path().ok_or_else(|| "No config directory is available".to_string())?;
        self.save_to(&path)
    }

    /// Serializes and writes settings to an explicit path, returning that path
    /// on success so callers can report the saved destination consistently.
    pub(crate) fn save_to(&self, path: &Path) -> Result<PathBuf, String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_replaceable(path, &text)?;
        Ok(path.to_path_buf())
    }
}

/// Local, machine-specific update-check state (`update_state.json` in
/// `app_paths::data_dir()`) — separate from [`Settings`] because it isn't a
/// user preference and shouldn't roam. Loaded/saved by the manual check
/// (#180); auto-check (#181) will update it the same way.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// RFC 3339 timestamp of the last successful update check, if any.
    pub last_check: Option<String>,
    /// A version the user explicitly dismissed/skipped, so later checks don't
    /// re-prompt for it.
    pub skipped_version: Option<String>,
}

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

/// Whether a startup auto-check should run now, per issue #181: the setting
/// must be on, and either no successful check has ever completed or the last
/// one is more than [`AUTO_CHECK_INTERVAL_HOURS`] old. `last_check` is the raw
/// RFC 3339 string from [`UpdateState`]; an unparseable value (corrupt/hand-
/// edited state file) is treated the same as "no prior check" so a check
/// still runs rather than getting stuck silently throttled forever.
pub fn should_auto_check(
    auto_check_updates: bool,
    last_check: Option<&str>,
    now: DateTime<Utc>,
) -> bool {
    if !auto_check_updates {
        return false;
    }
    let Some(last_check) = last_check else {
        return true;
    };
    let Ok(last_check) = DateTime::parse_from_rfc3339(last_check) else {
        return true;
    };
    now.signed_duration_since(last_check) >= chrono::Duration::hours(AUTO_CHECK_INTERVAL_HOURS)
}

/// Whether an `Available` outcome for `version` should stay silent because the
/// user already dismissed it — a newer version than `skipped_version` still
/// notifies, per issue #181's acceptance criterion.
pub fn is_dismissed(version: &rpe_update::Version, skipped_version: Option<&str>) -> bool {
    let Some(skipped_version) = skipped_version else {
        return false;
    };
    let Some(skipped_version) = rpe_update::Version::parse_plain(skipped_version) else {
        return false;
    };
    *version <= skipped_version
}

/// The settings/keybindings persistence cluster lifted out of `RpeApp`
/// (#389): the loaded values plus the destinations they are written back to.
///
/// Owning `keymap_path` here is what removed one of the crate's two
/// `cfg(not(test))` forks: [`Self::save_keymap`] is a single code path taken
/// by both the shipped binary and the tests, differing only in whether
/// `keymap_path` is set.
pub struct SettingsFlow {
    /// Keyboard bindings loaded from the user profile, with defaults as fallback.
    pub keymap: crate::keymap::Keymap,
    /// Keymap destination. `None` — the production default — uses the keymap's
    /// own config-dir path; tests point it at a temp dir so no test writes to
    /// the user's real profile.
    pub keymap_path: Option<PathBuf>,
    /// General settings (auto-check-for-updates, update channel) loaded from
    /// the user profile, with defaults as fallback.
    pub settings: Settings,
    /// Settings destination selected once at startup. Keeping it with the app
    /// prevents later saves from observing a changed process environment.
    pub settings_path: Option<PathBuf>,
}

impl SettingsFlow {
    /// Builds the flow from the startup-resolved `settings_path`, loading
    /// settings from it when present.
    pub fn new(keymap: crate::keymap::Keymap, settings_path: Option<PathBuf>) -> Self {
        Self {
            keymap,
            keymap_path: None,
            settings: settings_path
                .as_deref()
                .map(Settings::load_from)
                .unwrap_or_default(),
            settings_path,
        }
    }

    /// Writes `keymap` to [`Self::keymap_path`], falling back to the keymap's
    /// own default destination. Returns the path written on success.
    pub fn save_keymap(&self, keymap: &crate::keymap::Keymap) -> Result<PathBuf, String> {
        self.keymap_path.as_deref().map_or_else(
            || crate::keymap_desktop::save(keymap),
            |path| keymap.save_to_path(path).map(|()| path.to_path_buf()),
        )
    }

    /// Writes the app's settings to its construction-time destination.
    pub fn persist(&self) -> Result<PathBuf, String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or_else(|| "No config directory is available".to_string())?;
        self.settings.save_to(path)
    }
}

fn load_from_path<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn settings_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV) {
        return Some(PathBuf::from(dir).join(SETTINGS_FILE));
    }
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
pub(crate) fn write_replaceable(path: &Path, text: &str) -> Result<(), String> {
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
        assert!(!Settings::default().clip_overlay_flash);
    }

    #[test]
    fn settings_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(SETTINGS_FILE);
        let settings = Settings {
            auto_check_updates: false,
            channel: Channel::Stable,
            collapsed_folders: BTreeSet::from([
                PathBuf::from("/photos/2024"),
                PathBuf::from("/photos/2025/trip"),
            ]),
            clip_overlay_flash: true,
            ..Settings::default()
        };
        settings.save_to(&path).unwrap();
        assert!(path.is_file());
        assert!(!path.with_extension("tmp").exists());

        let loaded: Settings = load_from_path(&path).expect("round-tripped settings must parse");
        assert_eq!(loaded, settings);
        // The collapsed-folder set must survive the round trip so the library
        // tree opens in the same shape after a restart (#230).
        assert!(loaded
            .collapsed_folders
            .contains(&PathBuf::from("/photos/2024")));
        assert!(loaded
            .collapsed_folders
            .contains(&PathBuf::from("/photos/2025/trip")));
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

    #[test]
    fn auto_check_is_off_when_the_setting_is_off_even_with_no_prior_check() {
        assert!(!should_auto_check(false, None, Utc::now()));
    }

    #[test]
    fn auto_check_runs_on_first_launch_with_no_prior_check() {
        assert!(should_auto_check(true, None, Utc::now()));
    }

    #[test]
    fn auto_check_is_throttled_within_24h_of_the_last_check() {
        let now = "2026-07-14T12:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let last_check = "2026-07-14T00:00:01Z"; // 11h59m59s ago
        assert!(!should_auto_check(true, Some(last_check), now));
    }

    #[test]
    fn auto_check_runs_again_after_24h() {
        let now = "2026-07-14T12:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let last_check = "2026-07-13T11:59:59Z"; // exactly 24h + 1s ago
        assert!(should_auto_check(true, Some(last_check), now));
    }

    #[test]
    fn auto_check_runs_at_exactly_the_24h_boundary() {
        let now = "2026-07-14T12:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let last_check = "2026-07-13T12:00:00Z"; // exactly 24h ago
        assert!(should_auto_check(true, Some(last_check), now));
    }

    #[test]
    fn auto_check_runs_when_the_last_check_timestamp_is_unparseable() {
        assert!(should_auto_check(true, Some("not-a-timestamp"), Utc::now()));
    }

    fn v(s: &str) -> rpe_update::Version {
        rpe_update::Version::parse_plain(s).unwrap()
    }

    #[test]
    fn not_dismissed_when_no_version_was_skipped() {
        assert!(!is_dismissed(&v("1.2.3"), None));
    }

    #[test]
    fn dismissed_when_the_version_matches_the_skipped_one() {
        assert!(is_dismissed(&v("1.2.3"), Some("1.2.3")));
    }

    #[test]
    fn dismissed_when_the_version_is_older_than_the_skipped_one() {
        // Shouldn't happen in practice (the feed only reports newer releases)
        // but the comparison should still hold rather than notify.
        assert!(is_dismissed(&v("1.0.0"), Some("1.2.3")));
    }

    #[test]
    fn not_dismissed_when_a_newer_version_than_the_skipped_one_is_found() {
        assert!(!is_dismissed(&v("1.3.0"), Some("1.2.3")));
    }

    #[test]
    fn not_dismissed_when_the_skipped_version_is_unparseable() {
        assert!(!is_dismissed(&v("1.2.3"), Some("not-a-version")));
    }
}
