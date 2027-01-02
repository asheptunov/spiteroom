//! Device-local identities and opaque Files grants.
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Grant {
    pub name: String,
    pub bookmark: Vec<u8>,
    pub folder: bool,
    #[serde(default)]
    pub managed: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PhotoSource {
    pub grant: Arc<Grant>,
    pub relative: PathBuf,
    pub hash: String,
}

impl PhotoSource {
    pub fn managed(relative: PathBuf, hash: String) -> Self {
        Self {
            grant: Arc::new(Grant {
                name: "On this iPad".into(),
                bookmark: Vec::new(),
                folder: true,
                managed: true,
            }),
            relative,
            hash,
        }
    }

    pub fn name(&self) -> &str {
        self.relative
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.grant.name)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    hash: String,
    source: usize,
    relative: PathBuf,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Registry {
    sources: Vec<Arc<Grant>>,
    photos: Vec<Entry>,
    #[serde(default)]
    alternatives: Vec<Entry>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut registry: Self =
                    serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                if registry
                    .photos
                    .iter()
                    .chain(&registry.alternatives)
                    .any(|entry| entry.source >= registry.sources.len())
                {
                    return Err("Invalid source in photo library".into());
                }
                registry
                    .photos
                    .sort_by(|left, right| left.hash.cmp(&right.hash));
                registry
                    .alternatives
                    .sort_by(|left, right| left.hash.cmp(&right.hash));
                Ok(registry)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn prepare(&self, path: &Path, photos: Vec<PhotoSource>) -> Result<Self, String> {
        let mut updated: BTreeMap<String, Vec<PhotoSource>> = BTreeMap::new();
        // Keep older grants as fallbacks when a source is renamed or a second
        // drive holds identical bytes. The newest verified selection is tried first.
        for entry in self.alternatives.iter().rev().chain(&self.photos) {
            let photo = self.source(entry);
            updated
                .entry(photo.hash.clone())
                .or_default()
                .insert(0, photo);
        }
        for photo in photos {
            let bindings = updated.entry(photo.hash.clone()).or_default();
            bindings.retain(|existing| existing != &photo);
            bindings.insert(0, photo);
        }
        let mut registry = Self::default();
        let mut source_indices = HashMap::new();
        for (_, mut bindings) in updated {
            // A verified local copy is preferred even after opening another
            // card or external drive containing the same photo.
            bindings.sort_by_key(|photo| !photo.grant.managed);
            for (index, photo) in bindings.into_iter().enumerate() {
                let source = *source_indices
                    .entry(photo.grant.clone())
                    .or_insert_with(|| {
                        registry.sources.push(photo.grant);
                        registry.sources.len() - 1
                    });
                let entry = Entry {
                    hash: photo.hash,
                    source,
                    relative: photo.relative,
                };
                if index == 0 {
                    registry.photos.push(entry);
                } else {
                    registry.alternatives.push(entry);
                }
            }
        }
        let bytes = serde_json::to_vec(&registry).map_err(|error| error.to_string())?;
        let mut temporary =
            std::fs::File::create(path.with_extension("tmp")).map_err(|error| error.to_string())?;
        temporary
            .write_all(&bytes)
            .and_then(|_| temporary.sync_all())
            .map_err(|error| error.to_string())?;
        Ok(registry)
    }

    pub fn commit(path: &Path) -> Result<(), String> {
        std::fs::rename(path.with_extension("tmp"), path).map_err(|error| error.to_string())
    }

    pub fn sync_committed(path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::File::open(parent)
                .and_then(|dir| dir.sync_all())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn source(&self, entry: &Entry) -> PhotoSource {
        PhotoSource {
            hash: entry.hash.clone(),
            grant: self.sources[entry.source].clone(),
            relative: entry.relative.clone(),
        }
    }

    pub fn preferred_name(&self, hash: &str) -> Option<&str> {
        let index = self
            .photos
            .partition_point(|entry| entry.hash.as_str() < hash);
        let entry = self.photos.get(index).filter(|entry| entry.hash == hash)?;
        Some(
            entry
                .relative
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&self.sources[entry.source].name),
        )
    }

    pub fn candidates(&self, hash: &str) -> Vec<PhotoSource> {
        fn matching<'a>(entries: &'a [Entry], hash: &'a str) -> impl Iterator<Item = &'a Entry> {
            let start = entries.partition_point(|entry| entry.hash.as_str() < hash);
            entries[start..]
                .iter()
                .take_while(move |entry| entry.hash == hash)
        }
        matching(&self.photos, hash)
            .chain(matching(&self.alternatives, hash))
            .map(|entry| self.source(entry))
            .collect()
    }

    pub(crate) fn has_unmatched_hashes(&self, hashes: &HashMap<String, PathBuf>) -> bool {
        self.photos
            .iter()
            .chain(&self.alternatives)
            .any(|entry| !hashes.contains_key(&entry.hash))
    }

    /// Keep the bindings of every surviving content identity, preserving
    /// candidate order and compacting unused private Files grants.
    pub(crate) fn retain_hashes(&mut self, hashes: &HashMap<String, PathBuf>) {
        self.photos.retain(|entry| hashes.contains_key(&entry.hash));
        self.alternatives
            .retain(|entry| hashes.contains_key(&entry.hash));
        let mut indices = HashMap::new();
        let mut sources = Vec::new();
        for entry in self.photos.iter_mut().chain(&mut self.alternatives) {
            entry.source = *indices.entry(entry.source).or_insert_with(|| {
                sources.push(self.sources[entry.source].clone());
                sources.len() - 1
            });
        }
        self.sources = sources;
    }

    /// Change only existing private bindings. Never creates a grant or alters
    /// the independently selected Files alternatives.
    pub(crate) fn map_managed_paths(
        &mut self,
        mut map: impl FnMut(&str, &Path) -> Result<Option<PathBuf>, String>,
    ) -> Result<bool, String> {
        let mut changed = false;
        for entry in self.photos.iter_mut().chain(&mut self.alternatives) {
            if self.sources[entry.source].managed {
                if let Some(path) = map(&entry.hash, &entry.relative)? {
                    if path != entry.relative {
                        entry.relative = path;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            let mut seen = std::collections::HashSet::new();
            for entry in &self.photos {
                if self.sources[entry.source].managed {
                    seen.insert((entry.hash.clone(), entry.relative.clone()));
                }
            }
            self.alternatives.retain(|entry| {
                !self.sources[entry.source].managed
                    || seen.insert((entry.hash.clone(), entry.relative.clone()))
            });
        }
        Ok(changed)
    }

    pub(crate) fn save_durable(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or("Photo library storage is unavailable.")?;
        if !std::fs::symlink_metadata(path)
            .map_err(|error| error.to_string())?
            .is_file()
        {
            return Err("Photo library source access is unavailable.".into());
        }
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        file.write_all(&serde_json::to_vec(self).map_err(|error| error.to_string())?)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|error| error.to_string())?;
        file.persist(path).map_err(|error| error.to_string())?;
        Self::sync_committed(path)
    }

    pub fn len(&self) -> usize {
        self.photos.len()
    }

    pub fn photo(&self, index: usize) -> PhotoSource {
        self.source(&self.photos[index])
    }
}
