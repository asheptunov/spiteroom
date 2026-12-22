//! Matching XMP sidecars to photos by name.
use super::problem::Problem;
use crate::file_ops::folded;
use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Files that commonly share one `IMG_1.xmp` with a RAW of the same name.
const OTHER_PHOTOS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jxl", "tif", "tiff", "heic", "heif", "hif", "avif", "webp", "png",
    "psd", "psb", "mov", "mp4",
];

pub(super) fn is_photo(name: &str) -> bool {
    let path = Path::new(name);
    rpe_core::is_supported(path)
        || path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| OTHER_PHOTOS.iter().any(|o| e.eq_ignore_ascii_case(o)))
}

fn is_xmp(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
}

/// Filename without its last extension, folded for comparison.
pub(super) fn stem(name: &str) -> String {
    folded(Path::new(name).file_stem().unwrap_or(OsStr::new(name)))
}

/// Folder listings, read once per batch.
#[derive(Default)]
pub(super) struct Folders(HashMap<PathBuf, HashMap<String, Vec<String>>>);

impl Folders {
    /// Files in `dir` whose name without the extension matches `stem`.
    fn with_stem(&mut self, dir: &Path, stem: &str) -> &[String] {
        let by_stem = self.0.entry(dir.into()).or_insert_with(|| {
            let mut by_stem: HashMap<String, Vec<String>> = HashMap::new();
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    by_stem.entry(self::stem(&name)).or_default().push(name);
                }
            }
            by_stem
        });
        by_stem.get(stem).map(Vec::as_slice).unwrap_or_default()
    }

    /// Photos named like `name`, apart from the extension.
    pub fn photos_like(&mut self, dir: &Path, name: &str) -> Vec<String> {
        let mut names = self.with_stem(dir, &stem(name)).to_vec();
        names.retain(|n| is_photo(n));
        names
    }

    /// XMP files that applications would read for a photo called `name`.
    pub fn sidecars(&mut self, dir: &Path, name: &str) -> Sidecars {
        let xmp = |names: &[String]| names.iter().filter(|n| is_xmp(n)).cloned().collect();
        let mut by_stem: Vec<String> = xmp(self.with_stem(dir, &stem(name)));
        let by_name: Vec<String> = xmp(self.with_stem(dir, &folded(OsStr::new(name))));
        // macOS also matches other Unicode forms of the name, which the listing
        // shows with a different spelling.
        let usual = Path::new(name).with_extension("xmp");
        if by_stem.is_empty() && !name.is_ascii() && dir.join(&usual).exists() {
            by_stem.push(usual.to_string_lossy().into_owned());
        }
        Sidecars { by_stem, by_name }
    }
}

/// `IMG_1.xmp` and `IMG_1.ARW.xmp`, the two naming conventions.
pub(super) struct Sidecars {
    pub by_stem: Vec<String>,
    pub by_name: Vec<String>,
}

impl Sidecars {
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.by_stem.iter().chain(&self.by_name)
    }

    /// The sidecars of `photo` with their names after it becomes `renamed`.
    pub fn renamed(&self, photo: &str, renamed: &str) -> Result<Vec<(String, String)>, Problem> {
        if self.by_stem.len() > 1 || self.by_name.len() > 1 {
            return Err(Problem::SidecarAmbiguous(photo.into()));
        }
        let stem = Path::new(renamed).file_stem().and_then(OsStr::to_str);
        let pairs = [
            (&self.by_stem, stem.unwrap_or(renamed)),
            (&self.by_name, renamed),
        ];
        Ok(pairs
            .into_iter()
            .filter_map(|(names, base)| {
                let old = names.first()?;
                let extension = Path::new(old).extension()?.to_str()?;
                Some((old.clone(), format!("{base}.{extension}")))
            })
            .collect())
    }
}
