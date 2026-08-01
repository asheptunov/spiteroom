//! User-owned Develop preset storage.
//!
//! The portable preset object lives in `rpe-core`; this module owns the
//! per-profile JSON library and its atomic CRUD operations.

use std::path::{Path, PathBuf};

use rpe_core::{DevelopPreset, DevelopSettings, PresetOrigin, DEVELOP_PRESET_SCHEMA_VERSION};
use serde::{Deserialize, Serialize};

const PRESET_LIBRARY_SCHEMA_VERSION: u32 = 1;
const PRESET_LIBRARY_FILE: &str = "develop-presets.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UserPresetFile {
    schema_version: u32,
    presets: Vec<DevelopPreset>,
}

/// Built-in presets plus the mutable user library loaded at startup.
#[derive(Debug)]
pub(crate) struct PresetLibrary {
    built_ins: Vec<DevelopPreset>,
    users: Vec<DevelopPreset>,
    path: Option<PathBuf>,
}

impl PresetLibrary {
    /// Load the library next to `settings.json`. A malformed file is isolated:
    /// built-ins remain available and the caller gets a user-visible warning.
    pub(crate) fn load(settings_path: Option<&Path>) -> (Self, Option<String>) {
        let path = settings_path
            .and_then(Path::parent)
            .map(|parent| parent.join(PRESET_LIBRARY_FILE));
        let mut library = Self {
            built_ins: DevelopPreset::built_ins(),
            users: Vec::new(),
            path,
        };
        let Some(path) = library.path.clone() else {
            return (library, None);
        };

        match load_user_presets(&path, &library.built_ins) {
            Ok(users) => {
                library.users = users;
                (library, None)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (library, None),
            Err(error) => (
                library,
                Some(format!(
                    "Couldn't load Develop presets from {}: {error}",
                    path.display()
                )),
            ),
        }
    }

    pub(crate) fn built_ins(&self) -> &[DevelopPreset] {
        &self.built_ins
    }

    pub(crate) fn users(&self) -> &[DevelopPreset] {
        &self.users
    }

    pub(crate) fn save_current(
        &mut self,
        requested_name: &str,
        settings: &DevelopSettings,
    ) -> Result<String, String> {
        let name = self.unique_name(requested_name, None)?;
        let preset = DevelopPreset::user(&name, settings);
        preset.validate()?;
        let mut users = self.users.clone();
        users.push(preset);
        self.persist(&users)?;
        self.users = users;
        Ok(name)
    }

    pub(crate) fn rename(&mut self, index: usize, requested_name: &str) -> Result<String, String> {
        if index >= self.users.len() {
            return Err("the selected user preset no longer exists".to_string());
        }
        let name = self.unique_name(requested_name, Some(index))?;
        let mut users = self.users.clone();
        users[index].name = name.clone();
        users[index].validate()?;
        self.persist(&users)?;
        self.users = users;
        Ok(name)
    }

    pub(crate) fn delete(&mut self, index: usize) -> Result<String, String> {
        if index >= self.users.len() {
            return Err("the selected user preset no longer exists".to_string());
        }
        let mut users = self.users.clone();
        let removed = users.remove(index);
        self.persist(&users)?;
        self.users = users;
        Ok(removed.name)
    }

    fn unique_name(&self, requested: &str, except_user: Option<usize>) -> Result<String, String> {
        let base = requested.trim();
        if base.is_empty() {
            return Err("preset name cannot be empty".to_string());
        }
        let taken = |candidate: &str| {
            self.built_ins
                .iter()
                .any(|preset| preset.name.eq_ignore_ascii_case(candidate))
                || self.users.iter().enumerate().any(|(index, preset)| {
                    Some(index) != except_user && preset.name.eq_ignore_ascii_case(candidate)
                })
        };
        if !taken(base) {
            return Ok(base.to_string());
        }
        for suffix in 2.. {
            let candidate = format!("{base} ({suffix})");
            if !taken(&candidate) {
                return Ok(candidate);
            }
        }
        unreachable!("an unbounded numeric suffix always yields a unique preset name")
    }

    fn persist(&self, users: &[DevelopPreset]) -> Result<(), String> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| "No config directory is available for Develop presets".to_string())?;
        write_user_presets(path, users)
    }
}

fn load_user_presets(
    path: &Path,
    built_ins: &[DevelopPreset],
) -> Result<Vec<DevelopPreset>, std::io::Error> {
    let text = std::fs::read_to_string(path)?;
    let file: UserPresetFile = serde_json::from_str(&text).map_err(std::io::Error::other)?;
    if file.schema_version != PRESET_LIBRARY_SCHEMA_VERSION {
        return Err(std::io::Error::other(format!(
            "unsupported preset library schema {}; expected {}",
            file.schema_version, PRESET_LIBRARY_SCHEMA_VERSION
        )));
    }

    let mut seen: Vec<String> = built_ins
        .iter()
        .map(|preset| preset.name.to_ascii_lowercase())
        .collect();
    for preset in &file.presets {
        preset.validate().map_err(std::io::Error::other)?;
        if preset.schema_version != DEVELOP_PRESET_SCHEMA_VERSION {
            return Err(std::io::Error::other("unsupported preset schema"));
        }
        if preset.provenance.origin != PresetOrigin::User {
            return Err(std::io::Error::other(format!(
                "stored preset {:?} must have user provenance",
                preset.name
            )));
        }
        let folded = preset.name.to_ascii_lowercase();
        if seen.contains(&folded) {
            return Err(std::io::Error::other(format!(
                "duplicate preset name {:?}",
                preset.name
            )));
        }
        seen.push(folded);
    }
    Ok(file.presets)
}

fn write_user_presets(path: &Path, users: &[DevelopPreset]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let text = serde_json::to_string_pretty(&UserPresetFile {
        schema_version: PRESET_LIBRARY_SCHEMA_VERSION,
        presets: users.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, text)
        .map_err(|error| format!("{}: {error}", temporary.display()))?;
    if let Ok(file) = std::fs::File::open(&temporary) {
        let _ = file.sync_all();
    }
    // Unix rename replaces the destination atomically. Windows rename does
    // not, so preserve the last valid library while replacing it and restore
    // that backup if the final move fails.
    #[cfg(windows)]
    {
        let backup = path.with_extension("bak");
        let had_existing = path.exists();
        if had_existing {
            std::fs::copy(path, &backup)
                .map_err(|error| format!("{}: {error}", backup.display()))?;
            std::fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))?;
        }
        if let Err(error) = std::fs::rename(&temporary, path) {
            if had_existing {
                let _ = std::fs::rename(&backup, path);
            }
            return Err(format!(
                "{} -> {}: {error}",
                temporary.display(),
                path.display()
            ));
        }
        if had_existing {
            let _ = std::fs::remove_file(backup);
        }
    }
    #[cfg(not(windows))]
    std::fs::rename(&temporary, path)
        .map_err(|error| format!("{} -> {}: {error}", temporary.display(), path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_store_suffixes_duplicates_and_round_trips_crud() {
        let config = tempfile::tempdir().unwrap();
        let settings_path = config.path().join("settings.json");
        let (mut library, warning) = PresetLibrary::load(Some(&settings_path));
        assert_eq!(warning, None);

        let first = library
            .save_current(
                "Warm",
                &DevelopSettings {
                    exposure: 0.5,
                    ..DevelopSettings::default()
                },
            )
            .unwrap();
        let second = library
            .save_current(
                "warm",
                &DevelopSettings {
                    exposure: 1.0,
                    ..DevelopSettings::default()
                },
            )
            .unwrap();
        let built_in_collision = library
            .save_current("Neutral", &DevelopSettings::default())
            .unwrap();
        assert_eq!(first, "Warm");
        assert_eq!(second, "warm (2)");
        assert_eq!(built_in_collision, "Neutral (2)");

        assert_eq!(library.rename(1, "Warm").unwrap(), "Warm (2)");
        assert_eq!(library.delete(0).unwrap(), "Warm");

        let (reloaded, warning) = PresetLibrary::load(Some(&settings_path));
        assert_eq!(warning, None);
        assert_eq!(reloaded.users().len(), 2);
        assert_eq!(reloaded.users()[0].name, "Warm (2)");
        assert_eq!(reloaded.users()[0].payload.settings.exposure, 1.0);
    }

    #[test]
    fn preset_store_reports_malformed_and_unsupported_files() {
        let config = tempfile::tempdir().unwrap();
        let settings_path = config.path().join("settings.json");
        let preset_path = config.path().join(PRESET_LIBRARY_FILE);
        std::fs::write(&preset_path, "{ definitely not json").unwrap();

        let (library, warning) = PresetLibrary::load(Some(&settings_path));
        assert!(library.users().is_empty());
        assert!(warning.unwrap().contains("Couldn't load Develop presets"));

        std::fs::write(&preset_path, r#"{"schema_version":999,"presets":[]}"#).unwrap();
        let (_, warning) = PresetLibrary::load(Some(&settings_path));
        assert!(warning
            .unwrap()
            .contains("unsupported preset library schema"));
    }
}
