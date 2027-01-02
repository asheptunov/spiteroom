//! Device-local identities and opaque Files grants.
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Grant {
    pub name: String,
    pub bookmark: Vec<u8>,
    pub folder: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PhotoSource {
    pub grant: Arc<Grant>,
    pub relative: PathBuf,
    pub hash: String,
}

impl PhotoSource {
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
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let registry: Self =
                    serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                if registry
                    .photos
                    .iter()
                    .any(|entry| entry.source >= registry.sources.len())
                {
                    return Err("Invalid source in photo library".into());
                }
                Ok(registry)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn prepare(&self, path: &Path, photos: Vec<PhotoSource>) -> Result<Self, String> {
        let mut updated: BTreeMap<_, _> = self
            .photos
            .iter()
            .map(|entry| (entry.hash.clone(), self.source(entry)))
            .collect();
        for photo in photos {
            updated.insert(photo.hash.clone(), photo);
        }
        let mut registry = Self::default();
        let mut source_indices = HashMap::new();
        for (_, photo) in updated {
            let source = *source_indices
                .entry(photo.grant.clone())
                .or_insert_with(|| {
                    registry.sources.push(photo.grant);
                    registry.sources.len() - 1
                });
            registry.photos.push(Entry {
                hash: photo.hash,
                source,
                relative: photo.relative,
            });
        }
        let bytes = serde_json::to_vec(&registry).map_err(|error| error.to_string())?;
        std::fs::write(path.with_extension("tmp"), bytes).map_err(|error| error.to_string())?;
        Ok(registry)
    }

    pub fn commit(path: &Path) -> Result<(), String> {
        std::fs::rename(path.with_extension("tmp"), path).map_err(|error| error.to_string())
    }

    fn source(&self, entry: &Entry) -> PhotoSource {
        PhotoSource {
            hash: entry.hash.clone(),
            grant: self.sources[entry.source].clone(),
            relative: entry.relative.clone(),
        }
    }

    pub fn len(&self) -> usize {
        self.photos.len()
    }

    pub fn photo(&self, index: usize) -> PhotoSource {
        self.source(&self.photos[index])
    }
}
