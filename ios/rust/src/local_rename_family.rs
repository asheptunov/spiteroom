//! Validate and locate exactly the confirmed file family under the current private root.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

fn fold(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Member {
    pub(super) old: String,
    pub(super) new: String,
    pub(super) identity: FileIdentity,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Intent {
    pub(super) version: u32,
    pub(super) hash: String,
    pub(super) members: Vec<Member>,
}

pub(super) struct Located {
    pub(super) at_new: bool,
    pub(super) identity: FileIdentity,
}

impl Intent {
    pub(super) fn directory(&self, root: &Path) -> Result<PathBuf> {
        if self.version != 1 || self.members.is_empty() || self.members.len() > 3 {
            return Err("The unfinished rename cannot be verified.".into());
        }
        let primary = &self.members[0];
        if primary.identity.sha256() != Some(&self.hash)
            || !rpe_core::is_supported(Path::new(&primary.old))
        {
            return Err("The unfinished rename has an invalid original identity.".into());
        }
        let stem = Path::new(&primary.new)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Invalid new filename.")?;
        if private_copy::filename(Path::new(&primary.old), stem).map_err(message)? != primary.new {
            return Err("The new filename does not match the original's extension.".into());
        }
        let old_stem = Path::new(&primary.old)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Invalid original filename.")?;
        let mut names = HashSet::new();
        for (index, file) in self.members.iter().enumerate() {
            for n in [&file.old, &file.new] {
                relative(&self.hash, n)?;
                if !names.insert(fold(n)) {
                    return Err("Choose a different filename.".into());
                }
            }
            if file.identity.sha256().is_none() {
                return Err("The unfinished rename lacks a file checksum.".into());
            }
            if index > 0 {
                let path = Path::new(&file.old);
                let extension = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid sidecar.")?;
                let base = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid sidecar.")?;
                let target = if fold(base) == fold(old_stem) {
                    stem
                } else if fold(base) == fold(&primary.old) {
                    &primary.new
                } else {
                    return Err("Invalid sidecar.".into());
                };
                if !extension.eq_ignore_ascii_case("xmp")
                    || file.new != format!("{target}.{extension}")
                {
                    return Err("Invalid sidecar.".into());
                }
            }
        }
        let path =
            card_copy::managed_location(root, &relative(&self.hash, &primary.old)?, &self.hash)
                .map_err(message)?;
        Ok(path.parent().unwrap().to_owned())
    }

    /// Verify every file before moving any. Only exact directory entries can
    /// identify a file; aliases, unexpected companions and collisions fail closed.
    pub(super) fn locations(&self, directory: &Path) -> Result<Vec<Located>> {
        let mut listed = HashSet::new();
        for entry in fs::read_dir(directory).map_err(message)? {
            let entry = entry.map_err(message)?;
            let filename = name(&entry.path())?;
            if !self
                .members
                .iter()
                .any(|f| f.old == filename || f.new == filename)
            {
                return Err(format!(
                    "Check the companion file {filename} before renaming this original."
                ));
            }
            listed.insert(filename);
        }
        self.members
            .iter()
            .map(|file| {
                let old = directory.join(&file.old);
                let new = directory.join(&file.new);
                let at_new = listed.contains(&file.new);
                if listed.contains(&file.old) == at_new || exists(&old)? == exists(&new)? {
                    return Err(format!("Could not verify the names for {}.", file.old));
                }
                let found = identity(if at_new { &new } else { &old })?;
                // A sandbox restored from a filesystem copy can have entirely new
                // file identifiers. Exact family names, private directories,
                // single regular links, byte lengths and hashes are the durable proof.
                if file.identity.size() != found.size() || file.identity.sha256() != found.sha256()
                {
                    return Err(format!("{} changed during the rename.", file.old));
                }
                Ok(Located {
                    at_new,
                    identity: found,
                })
            })
            .collect()
    }
}
