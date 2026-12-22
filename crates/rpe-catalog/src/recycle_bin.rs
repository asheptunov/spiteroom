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

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MB: u64 = 1024 * 1024;

/// The two values Windows keeps for each bin.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bin {
    pub nuke_on_delete: Option<u32>,
    pub max_capacity_mb: Option<u32>,
}

/// Everything except its current contents that decides whether a file on one
/// drive can be recycled.
#[derive(Debug, Clone, Default)]
pub struct BinSettings {
    /// The root of the drive, whose folders all share one allowance.
    pub volume: PathBuf,
    pub no_recycle_policy: Option<u32>,
    pub size_policy_percent: Option<u32>,
    /// The drive's bin, and that of a redirected folder holding the file. Each
    /// has to accept the file.
    pub bins: Vec<Bin>,
    pub drive_bytes: u64,
}

/// What would happen to a deleted file.
#[derive(Debug, Clone)]
pub enum BinState {
    /// It goes to a bin with these settings.
    Limited(BinSettings),
    /// The drive has no Recycle Bin, so Windows would erase the file.
    Absent,
    /// The system reports an error rather than deleting, so trying is the check.
    TrashDecides,
}

/// Where the Recycle Bin settings come from. Tests supply their own, so they do
/// not depend on the computer they run on.
pub trait RecycleBins {
    fn bin_for(&self, path: &Path) -> io::Result<BinState>;

    /// What this person's bin on the drive already holds. Can be slow.
    fn used_bytes(&self, volume: &Path) -> io::Result<u64>;
}

impl<T: RecycleBins + ?Sized> RecycleBins for Arc<T> {
    fn bin_for(&self, path: &Path) -> io::Result<BinState> {
        (**self).bin_for(path)
    }

    fn used_bytes(&self, volume: &Path) -> io::Result<u64> {
        (**self).used_bytes(volume)
    }
}

/// This computer's settings.
#[cfg(windows)]
pub struct SystemBins;

#[cfg(windows)]
impl RecycleBins for SystemBins {
    fn bin_for(&self, path: &Path) -> io::Result<BinState> {
        let found = windows::settings(path)?;
        Ok(found.map_or(BinState::Absent, BinState::Limited))
    }

    fn used_bytes(&self, volume: &Path) -> io::Result<u64> {
        windows::used_bytes(volume)
    }
}

/// macOS and Linux report an error when a volume has no Trash.
#[cfg(not(windows))]
pub use TrashDecides as SystemBins;

/// For a Trash that never deletes permanently, such as a test's.
pub struct TrashDecides;

impl RecycleBins for TrashDecides {
    fn bin_for(&self, _path: &Path) -> io::Result<BinState> {
        Ok(BinState::TrashDecides)
    }

    fn used_bytes(&self, _volume: &Path) -> io::Result<u64> {
        Ok(0)
    }
}

/// Why a file of `size` bytes could not be restored after deletion, if so, when
/// the bin already holds `used` bytes.
pub(crate) fn refusal(settings: &BinSettings, used: u64, size: u64) -> Option<&'static str> {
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
    if used.saturating_add(size) > limit {
        return Some("this drive’s Recycle Bin is too full, so the file was kept. Empty the Recycle Bin and try again");
    }
    None
}
#[cfg(windows)]
#[path = "recycle_bin_windows.rs"]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * MB;

    fn drive(bin: Bin) -> BinSettings {
        BinSettings {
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
        assert_eq!(refusal(&settings, 0, MB), None);
        assert_eq!(refusal(&settings, 0, 100 * MB), None, "at the limit");
        let over = refusal(&settings, 0, 100 * MB + 1).unwrap();
        assert!(over.contains("too large"));
    }

    #[test]
    fn a_bin_turned_off_by_the_user_or_a_policy_takes_nothing() {
        let by_policy = BinSettings {
            no_recycle_policy: Some(1),
            ..drive(bin(0, 100))
        };
        for settings in [drive(bin(1, 100)), by_policy] {
            assert!(refusal(&settings, 0, 0).unwrap().contains("turned off"));
        }
        let policy_disabled = BinSettings {
            no_recycle_policy: Some(0),
            ..drive(bin(0, 100))
        };
        assert_eq!(refusal(&policy_disabled, 0, MB), None);
    }

    #[test]
    fn missing_values_mean_on_with_a_cautious_limit() {
        let settings = drive(Bin::default());
        assert_eq!(refusal(&settings, 0, 50 * GB), None);
        assert!(refusal(&settings, 0, 50 * GB + 1).is_some());
        let limit_only = drive(Bin {
            max_capacity_mb: Some(1),
            ..Default::default()
        });
        assert_eq!(refusal(&limit_only, 0, MB), None);
        assert!(refusal(&limit_only, 0, MB + 1).is_some());
        assert!(refusal(&drive(bin(1, 0)), 0, 0).is_some());
        let unknown_size = BinSettings {
            drive_bytes: 0,
            ..settings
        };
        assert!(refusal(&unknown_size, 0, 1).is_some());
    }

    #[test]
    fn the_strictest_of_folder_drive_and_policy_applies() {
        let mut settings = drive(bin(0, 100));
        settings.bins.push(bin(0, 10));
        assert!(refusal(&settings, 0, 11 * MB).is_some());
        settings.bins[1] = bin(1, 100);
        assert!(refusal(&settings, 0, MB).is_some());

        let capped = BinSettings {
            size_policy_percent: Some(1),
            ..drive(bin(0, 50_000))
        };
        assert_eq!(refusal(&capped, 0, 10 * GB), None);
        assert!(refusal(&capped, 0, 10 * GB + 1).is_some());
    }

    /// Overflowing the bin would erase what was put there a moment ago.
    #[test]
    fn a_file_that_would_push_others_out_is_refused() {
        let settings = drive(bin(0, 100));
        assert_eq!(refusal(&settings, 90 * MB, 10 * MB), None);
        let over = refusal(&settings, 90 * MB, 10 * MB + 1).unwrap();
        assert!(over.contains("full"));
    }
}
