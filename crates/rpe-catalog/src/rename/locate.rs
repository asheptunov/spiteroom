//! Finding where the files of an interrupted rename are now.
use super::{
    journal::File,
    problem::{name, Problem},
};
use crate::file_ops::{CheckDepth, FileIdentity, IdentityMatch, Recheck};
use std::path::{Path, PathBuf};

/// What one path holds, compared with a recorded file.
pub(super) enum Spot {
    /// The file itself, perhaps edited in place.
    Object,
    /// The same bytes, on a drive that cannot prove more.
    Contents,
    Other,
    Absent,
    Unknown(Problem),
}

pub(super) fn inspect(identity: &FileIdentity, path: &Path) -> Spot {
    let current = match FileIdentity::read(path) {
        Ok(current) => current,
        Err(_) => {
            return match identity.recheck(path, CheckDepth::Quick) {
                Ok(Recheck::Missing) => Spot::Absent,
                Ok(Recheck::Unreachable) => Spot::Unknown(Problem::Unreachable(name(path))),
                Ok(Recheck::Present(_)) => Spot::Other,
                Err(e) => Spot::Unknown(Problem::Failed(format!("{}: {e}", name(path)))),
            }
        }
    };
    if identity.compare(&current) == IdentityMatch::Same || identity.is_same_object(&current) {
        return Spot::Object;
    }
    if current.size() != identity.size() {
        return Spot::Other;
    }
    match FileIdentity::read_with_hash(path) {
        Ok(current) if current.sha256() == identity.sha256() => Spot::Contents,
        Ok(_) => Spot::Other,
        Err(_) => Spot::Unknown(Problem::InUse(name(path))),
    }
}

pub(super) struct Found {
    /// `None` when the recorded file no longer exists.
    pub at: Vec<Option<PathBuf>>,
    pub lost: Vec<PathBuf>,
    pub replaced_at_old_name: bool,
}

impl Found {
    pub fn locate(files: &[File]) -> Result<Self, Problem> {
        let mut found = Self {
            at: vec![None; files.len()],
            lost: Vec::new(),
            replaced_at_old_name: false,
        };
        let places = files.iter().map(places).collect::<Result<Vec<_>, _>>()?;
        // Identical files on a drive without lasting ids match each other's
        // names. Settle those with one candidate first.
        let mut order: Vec<usize> = (0..files.len()).collect();
        order.sort_by_key(|&i| places[i].len());
        for i in order {
            let place = places[i]
                .iter()
                .find(|p| !found.at.iter().flatten().any(|q| q == *p))
                .cloned();
            if place.is_none() {
                let old = &files[i].from;
                found.lost.push(old.clone());
                found.replaced_at_old_name |=
                    FileIdentity::read(old).is_ok() && !files.iter().any(|f| f.to == *old);
            }
            found.at[i] = place;
        }
        Ok(found)
    }
}

/// Every name of the group under which this file could be, best first.
fn places(file: &File) -> Result<Vec<PathBuf>, Problem> {
    let (mut objects, mut contents) = (Vec::new(), Vec::new());
    let mut unknown = None;
    for path in [&file.to, &file.from, &file.aside] {
        match inspect(&file.identity, path) {
            Spot::Object => objects.push(path.clone()),
            Spot::Contents => contents.push(path.clone()),
            // Name the photo as the user knows it, never the temporary name.
            Spot::Unknown(problem) if unknown.is_none() || *path == file.from => {
                unknown = Some(problem);
            }
            Spot::Unknown(_) => {}
            Spot::Other | Spot::Absent => {}
        }
    }
    let mut spots = if objects.is_empty() {
        contents
    } else {
        objects
    };
    if let (true, Some(problem)) = (spots.is_empty(), unknown) {
        return Err(problem);
    }
    // A case-only rename finds the file under both spellings. Use the name that
    // the folder lists.
    if spots.len() > 1 {
        if let Some(listed) = spots.iter().position(|p| is_listed(p)) {
            spots.swap(0, listed);
        }
    }
    Ok(spots)
}

/// Whether the folder has an entry with exactly this spelling.
pub(super) fn is_listed(path: &Path) -> bool {
    path.parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| Some(entry.file_name().as_os_str()) == path.file_name())
}
