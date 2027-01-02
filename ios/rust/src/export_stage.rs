//! Give every staged JPEG a distinct name, without replacing another file.
use rpe_catalog::file_ops::{rename_noreplace, RenameError};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub(crate) fn publish(
    output: &Path,
    folder: &Path,
    filename: &str,
    frame: u32,
    names: &mut HashSet<String>,
) -> Result<PathBuf, String> {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Photo");
    let stem = if frame == 0 {
        stem.to_owned()
    } else {
        format!("{stem}-{frame}")
    };
    for index in 1.. {
        let name = if index == 1 {
            format!("{stem}.jpg")
        } else {
            format!("{stem}-{index}.jpg")
        };
        if !names.insert(name.to_uppercase()) {
            continue;
        }
        let path = folder.join(name);
        match rename_noreplace(output, &path) {
            Ok(()) => return Ok(path),
            Err(RenameError::DestinationExists { .. }) => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_case_and_frame_names_preserve_existing_bytes() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("input.jpg");
        let folder = root.path().join("staging");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("photo.jpg"), b"existing").unwrap();
        let mut names = HashSet::new();
        for (filename, frame, bytes, expected) in [
            ("photo.ARW", 0, b"first".as_slice(), "photo-2.jpg"),
            ("PHOTO.CR3", 0, b"second".as_slice(), "PHOTO-3.jpg"),
            ("photo.ARW", 2, b"frame".as_slice(), "photo-2-2.jpg"),
        ] {
            std::fs::write(&input, bytes).unwrap();
            let path = publish(&input, &folder, filename, frame, &mut names).unwrap();
            assert_eq!(path.file_name().unwrap(), expected);
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            assert!(!input.exists());
        }
        assert_eq!(
            std::fs::read(folder.join("photo.jpg")).unwrap(),
            b"existing"
        );
    }
}
