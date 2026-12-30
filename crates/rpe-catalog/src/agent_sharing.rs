//! What the user lets an AI agent send from a catalog.
//!
//! Kept beside the catalog, so the app and the agent's server read the same
//! choice, and a copy of the catalog starts with everything off.

use crate::external::agent_folder;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sharing {
    /// Small pictures of photos the agent asks to see.
    pub previews: bool,
}

fn file(catalog: &Path) -> PathBuf {
    agent_folder(catalog).join("sharing.json")
}

/// The user's choice. Anything missing or unreadable counts as not allowed.
pub fn read(catalog: &Path) -> Sharing {
    std::fs::read(file(catalog))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Only the app calls this, when the user changes the setting.
pub fn save(catalog: &Path, sharing: Sharing) -> io::Result<()> {
    let file = file(catalog);
    std::fs::create_dir_all(agent_folder(catalog))?;
    let draft = file.with_extension("tmp");
    std::fs::write(&draft, serde_json::to_vec(&sharing)?)?;
    std::fs::rename(draft, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_shared_until_the_user_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = dir.path().join("photos.rpedb");
        assert!(!read(&catalog).previews);
        save(&catalog, Sharing { previews: true }).unwrap();
        assert!(read(&catalog).previews);
        assert!(!read(&dir.path().join("copy.rpedb")).previews);
        save(&catalog, Sharing { previews: false }).unwrap();
        assert!(!read(&catalog).previews);
        for broken in ["", "{\"previews\": \"yes\"}", "{}"] {
            std::fs::write(file(&catalog), broken).unwrap();
            assert!(!read(&catalog).previews, "{broken}");
        }
    }
}
