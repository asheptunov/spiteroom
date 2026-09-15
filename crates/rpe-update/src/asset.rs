//! Platform asset selection: picking the right release artifact for the
//! machine running the check.

use crate::feed::ReleaseAsset;

/// A shippable release target. Kept distinct from `std::env::consts::OS` /
/// `ARCH` strings so selection logic is table-driven and testable for
/// platforms other than the one running the test binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    WindowsX64,
    MacOs,
}

impl Platform {
    /// The platform this binary was built for, if it's one we ship a release
    /// asset for.
    ///
    /// Only `x86_64` is checked on Windows: that's the only Windows target
    /// `.github/workflows/release.yml` builds today. The macOS DMG is selected
    /// by file extension, never by the arch in its filename, so both `aarch64`
    /// and `x86_64` map to the same [`Platform::MacOs`] — even though releases
    /// currently ship arm64 only.
    pub fn current() -> Option<Platform> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "x86_64") => Some(Platform::WindowsX64),
            ("macos", _) => Some(Platform::MacOs),
            _ => None,
        }
    }

    /// The file extension of the release asset shipped for this platform.
    fn asset_extension(self) -> &'static str {
        match self {
            Platform::WindowsX64 => "msi",
            Platform::MacOs => "dmg",
        }
    }
}

/// Picks the release asset matching `platform` from a release's asset list,
/// by file extension (`.msi` on Windows, `.dmg` on macOS — see
/// `.github/workflows/release.yml`'s `spiteroom-windows-msi` /
/// `spiteroom-macos-dmg` artifacts).
///
/// Matching on extension rather than filename is what let the product rename
/// ship without breaking in-place updates for already-installed copies.
///
/// Returns `None` if no asset has a matching extension, e.g. a release
/// missing that platform's artifact.
pub fn select_asset(assets: &[ReleaseAsset], platform: Platform) -> Option<&ReleaseAsset> {
    let ext = platform.asset_extension();
    assets.iter().find(|a| {
        a.name
            .rsplit_once('.')
            .is_some_and(|(_, actual_ext)| actual_ext.eq_ignore_ascii_case(ext))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
            size: 1024,
        }
    }

    #[test]
    fn selects_msi_on_windows() {
        let assets = vec![
            asset("Spiteroom-1.0.0-x64.msi"),
            asset("Spiteroom-1.0.0.dmg"),
        ];
        let picked = select_asset(&assets, Platform::WindowsX64).unwrap();
        assert_eq!(picked.name, "Spiteroom-1.0.0-x64.msi");
    }

    #[test]
    fn selects_dmg_on_macos() {
        let assets = vec![
            asset("Spiteroom-1.0.0-x64.msi"),
            asset("Spiteroom-1.0.0.dmg"),
        ];
        let picked = select_asset(&assets, Platform::MacOs).unwrap();
        assert_eq!(picked.name, "Spiteroom-1.0.0.dmg");
    }

    #[test]
    fn no_matching_asset_returns_none() {
        let assets = vec![asset("Spiteroom-1.0.0-x64.msi")];
        assert!(select_asset(&assets, Platform::MacOs).is_none());
    }

    #[test]
    fn empty_asset_list_returns_none() {
        assert!(select_asset(&[], Platform::WindowsX64).is_none());
    }

    #[test]
    fn extension_match_is_case_insensitive() {
        let assets = vec![asset("Spiteroom-1.0.0.DMG")];
        assert!(select_asset(&assets, Platform::MacOs).is_some());
    }

    #[test]
    fn ignores_asset_with_no_extension() {
        let assets = vec![asset("SHA256SUMS"), asset("Spiteroom-1.0.0.dmg")];
        let picked = select_asset(&assets, Platform::MacOs).unwrap();
        assert_eq!(picked.name, "Spiteroom-1.0.0.dmg");
    }

    #[test]
    fn does_not_match_extension_as_substring() {
        // A checksums file or similarly-suffixed asset must not be picked
        // for an unrelated platform just because the name contains the ext.
        let assets = vec![asset("dmg-notes.txt")];
        assert!(select_asset(&assets, Platform::MacOs).is_none());
    }
}
