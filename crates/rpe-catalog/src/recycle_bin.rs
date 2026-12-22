//! Whether Windows would really keep a deleted file, asked before deleting it.
//!
//! Windows erases a file outright when its Recycle Bin is turned off or the
//! file does not fit, and clears the oldest items when the bin overflows. All
//! of that is refused up front: a file may only go where it can come back from.
//! Settings are read, never written.
//!
//! Sources, all under `HKCU\Software\Microsoft\Windows\CurrentVersion`:
//! - `Explorer\BitBucket\Volume\{volume GUID}`: `NukeOnDelete` (1 is off) and
//!   `MaxCapacity` in MB. Not documented by Microsoft; checked on Windows 11.
//! - `Explorer\BitBucket\KnownFolder\{folder GUID}`: the same values for a
//!   redirected Pictures or Documents folder, which has its own bin.
//! - `Policies\Explorer`: `NoRecycleFiles` and `RecycleBinSize` (a percentage).
//!
//! Missing values are normal: Windows writes a drive's key when its bin is first
//! used or configured. A missing switch means on. A missing limit means 5% of
//! the drive, which is never above Windows' own default (10% of the first 40 GB
//! and 5% of the rest). A value that exists but cannot be read is a refusal.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::Path;

const MB: u64 = 1024 * 1024;

/// The two values Windows keeps for each bin.
#[derive(Debug, Clone, Copy, Default)]
struct Bin {
    nuke_on_delete: Option<u32>,
    max_capacity_mb: Option<u32>,
}

/// Everything that decides whether a file on one drive can be recycled.
#[derive(Debug, Clone, Default)]
struct Settings {
    no_recycle_policy: Option<u32>,
    size_policy_percent: Option<u32>,
    /// The drive's bin, and that of a redirected folder holding the file. Each
    /// has to accept the file.
    bins: Vec<Bin>,
    drive_bytes: u64,
    /// What this person's bin on the drive already holds.
    used_bytes: u64,
}

/// Why a file of `size` bytes could not be restored after deletion, if so.
fn refusal(settings: &Settings, size: u64) -> Option<&'static str> {
    let on = |value: Option<u32>| value.is_some_and(|v| v != 0);
    if on(settings.no_recycle_policy) || settings.bins.iter().any(|b| on(b.nuke_on_delete)) {
        return Some("the Recycle Bin is turned off for this drive, so the file was kept");
    }
    let percent = |p: u32| settings.drive_bytes / 100 * u64::from(p);
    let policy = settings.size_policy_percent.map(percent);
    let own = settings.bins.iter().map(|bin| {
        bin.max_capacity_mb
            .map_or(percent(5), |mb| u64::from(mb) * MB)
    });
    let limit = own.chain(policy).min().unwrap_or(0);
    if size > limit {
        return Some("the file is too large for this drive’s Recycle Bin, so the file was kept");
    }
    if settings.used_bytes.saturating_add(size) > limit {
        return Some("this drive’s Recycle Bin is too full, so the file was kept. Empty the Recycle Bin and try again");
    }
    None
}

/// `Err` with the reason when the file at `path` could not be restored.
#[cfg(windows)]
pub(crate) fn check(path: &Path) -> Result<(), String> {
    let unreadable =
        |_| "the Recycle Bin settings could not be read, so the file was kept".to_string();
    let size = std::fs::symlink_metadata(path).map_err(unreadable)?.len();
    match windows::settings(path).map_err(unreadable)? {
        None => Err("this drive has no Recycle Bin, so the file was kept".into()),
        Some(settings) => refusal(&settings, size).map_or(Ok(()), |why| Err(why.into())),
    }
}

/// macOS and Linux report an error when a volume has no Trash rather than
/// deleting, so the attempt itself is the check.
#[cfg(not(windows))]
pub(crate) fn check(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
#[path = "recycle_bin_windows.rs"]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * MB;

    fn drive(bin: Bin) -> Settings {
        Settings {
            bins: vec![bin],
            drive_bytes: 1000 * GB,
            ..Default::default()
        }
    }

    fn bin(nuke: u32, mb: u32) -> Bin {
        Bin {
            nuke_on_delete: Some(nuke),
            max_capacity_mb: Some(mb),
        }
    }

    #[test]
    fn a_bin_that_is_on_takes_files_up_to_its_limit() {
        let settings = drive(bin(0, 100));
        assert_eq!(refusal(&settings, MB), None);
        assert_eq!(refusal(&settings, 100 * MB), None, "at the limit");
        let over = refusal(&settings, 100 * MB + 1).unwrap();
        assert!(over.contains("too large"));
    }

    #[test]
    fn a_bin_turned_off_by_the_user_or_a_policy_takes_nothing() {
        let by_policy = Settings {
            no_recycle_policy: Some(1),
            ..drive(bin(0, 100))
        };
        for settings in [drive(bin(1, 100)), by_policy] {
            assert!(refusal(&settings, 0).unwrap().contains("turned off"));
        }
        let policy_disabled = Settings {
            no_recycle_policy: Some(0),
            ..drive(bin(0, 100))
        };
        assert_eq!(refusal(&policy_disabled, MB), None);
    }

    #[test]
    fn missing_values_mean_on_with_a_cautious_limit() {
        let settings = drive(Bin::default());
        assert_eq!(refusal(&settings, 50 * GB), None);
        assert!(refusal(&settings, 50 * GB + 1).is_some());
        let limit_only = drive(Bin {
            max_capacity_mb: Some(1),
            ..Default::default()
        });
        assert_eq!(refusal(&limit_only, MB), None);
        assert!(refusal(&limit_only, MB + 1).is_some());
        assert!(refusal(&drive(bin(1, 0)), 0).is_some());
        let unknown_size = Settings {
            drive_bytes: 0,
            ..settings
        };
        assert!(refusal(&unknown_size, 1).is_some());
    }

    #[test]
    fn the_strictest_of_folder_drive_and_policy_applies() {
        let mut settings = drive(bin(0, 100));
        settings.bins.push(bin(0, 10));
        assert!(refusal(&settings, 11 * MB).is_some());
        settings.bins[1] = bin(1, 100);
        assert!(refusal(&settings, MB).is_some());

        let capped = Settings {
            size_policy_percent: Some(1),
            ..drive(bin(0, 50_000))
        };
        assert_eq!(refusal(&capped, 10 * GB), None);
        assert!(refusal(&capped, 10 * GB + 1).is_some());
    }

    /// Overflowing the bin would erase what was put there a moment ago.
    #[test]
    fn a_file_that_would_push_others_out_is_refused() {
        let settings = Settings {
            used_bytes: 90 * MB,
            ..drive(bin(0, 100))
        };
        assert_eq!(refusal(&settings, 10 * MB), None);
        assert!(refusal(&settings, 10 * MB + 1).unwrap().contains("full"));
    }
}
