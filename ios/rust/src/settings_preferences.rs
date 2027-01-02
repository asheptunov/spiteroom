use std::path::Path;

pub fn load(path: &Path) -> u32 {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value <= 2)
        .unwrap_or_default()
}

pub fn save(path: &Path, size: u32) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    write!(temporary, "{size}")?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_preferences_roundtrip_and_corruption() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("interface-size");
        assert_eq!(load(&path), 0);
        for size in [2, 1, 0] {
            save(&path, size).unwrap();
            assert_eq!(load(&path), size);
        }
        std::fs::write(&path, "invalid").unwrap();
        assert_eq!(load(&path), 0);
        std::fs::write(&path, "99").unwrap();
        assert_eq!(load(&path), 0);
    }
}
