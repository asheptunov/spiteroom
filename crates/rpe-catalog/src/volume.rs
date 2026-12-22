//! Which drive a path lives on, and whether it is connected.

use std::path::{Component, Path, PathBuf};

/// The drive or mount point a path belongs to: `E:\` or `\\server\share\` on
/// Windows, `/Volumes/Card` or `/media/user/Card` elsewhere, `/` for the system
/// disk. Purely lexical, so it also answers for a drive that is unplugged.
pub fn root(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    match parts.next()? {
        prefix @ Component::Prefix(_) => {
            let mut root = PathBuf::from(prefix.as_os_str());
            root.push(std::path::MAIN_SEPARATOR_STR);
            Some(root)
        }
        Component::RootDir => {
            let names: Vec<_> = parts.map(|c| c.as_os_str()).collect();
            let first = names.first().and_then(|n| n.to_str());
            let second = names.get(1).and_then(|n| n.to_str());
            let depth = match (first, second) {
                (Some("Volumes" | "mnt"), _) => 2,
                (Some("run"), Some("media")) => 4,
                (Some("media"), _) => 3,
                _ => 0,
            };
            // A path that stops short of a mount point is on the system disk.
            let depth = if names.len() > depth { depth } else { 0 };
            let mut root = PathBuf::from("/");
            root.extend(&names[..depth]);
            Some(root)
        }
        _ => None,
    }
}

/// Whether the drive holding `path` is unplugged or unmounted, as opposed to
/// the file alone being gone.
pub fn is_offline(path: &Path) -> bool {
    root(path).is_some_and(|root| !root.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_points_are_recognised_without_touching_the_disk() {
        for (path, expected) in [
            ("/Volumes/Card/DCIM/a.arw", "/Volumes/Card"),
            ("/media/me/Card/a.arw", "/media/me/Card"),
            ("/run/media/me/Card/a.arw", "/run/media/me/Card"),
            ("/mnt/e/a.arw", "/mnt/e"),
            ("/home/me/a.arw", "/"),
        ] {
            assert_eq!(root(Path::new(path)).unwrap(), Path::new(expected));
        }
        assert_eq!(root(Path::new("relative/a.arw")), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_drives_and_shares_are_roots() {
        assert_eq!(root(Path::new(r"E:\a\b.arw")).unwrap(), Path::new(r"E:\"));
        assert_eq!(
            root(Path::new(r"\\nas\photos\a\b.arw")).unwrap(),
            Path::new(r"\\nas\photos\")
        );
    }

    #[test]
    fn an_existing_folder_is_not_offline() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_offline(&dir.path().join("gone.arw")));
    }
}
