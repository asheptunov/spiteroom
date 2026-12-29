//! Refusing renames that would collide or separate a photo from its sidecar.
use super::{Batch, Holder};
use crate::{
    file_ops::{folded, same_file},
    rename::{
        problem::{name, Problem},
        rows::Rows,
        settle::may_alias,
        sidecar::stem,
    },
    AssetId,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

impl Batch {
    pub(super) fn is_active(&self, file: usize) -> bool {
        let items = &self.files[file].items;
        !items.is_empty() && items.iter().all(|&i| self.items[i].problem.is_none())
    }

    /// Reject items that cannot succeed. A rejected photo keeps its name, which
    /// can block others, so call this until it returns `false`.
    pub(super) fn reject_conflicts(&mut self, rows: &Rows) -> bool {
        let mut targets: HashMap<(PathBuf, String), usize> = HashMap::new();
        let mut leaving: HashSet<PathBuf> = HashSet::new();
        let mut moving: HashSet<AssetId> = HashSet::new();
        for (f, node) in self.files.iter().enumerate() {
            if self.is_active(f) {
                *targets.entry(place(&node.planned.to)).or_default() += 1;
                leaving.insert(node.planned.from.clone());
                moving.extend(node.planned.rows.iter().map(|(row, _)| row.asset));
            }
        }
        let mut arriving: HashMap<(PathBuf, String), Vec<usize>> = HashMap::new();
        for (i, item) in self.items.iter().enumerate() {
            if item.problem.is_none() {
                let key = (item.dir.clone(), stem(&item.new));
                arriving.entry(key).or_default().push(i);
            }
        }
        let mut rejected = Vec::new();
        for i in 0..self.items.len() {
            if self.items[i].problem.is_some() {
                continue;
            }
            let problem = self
                .name_conflict(i, &targets, &moving, rows)
                .or_else(|| self.sidecar_conflict(i, &leaving, &arriving));
            if let Some(problem) = problem {
                rejected.push((self.items[i].unit, problem));
            }
        }
        self.reject_units(rejected)
    }

    /// Reject whole units and everything waiting for one of their names.
    fn reject_units(&mut self, mut rejected: Vec<(usize, Problem)>) -> bool {
        let mut units: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, item) in self.items.iter().enumerate() {
            units.entry(item.unit).or_default().push(i);
            // Some were rejected on their own before this pass.
            if let Some(problem) = &item.problem {
                rejected.push((item.unit, problem.clone()));
            }
        }
        let mut waiting: HashMap<usize, Vec<usize>> = HashMap::new();
        for (f, node) in self.files.iter().enumerate() {
            if let Holder::File(other) = node.holder {
                waiting.entry(other).or_default().push(f);
            }
        }
        let mut changed = false;
        while let Some((unit, problem)) = rejected.pop() {
            for &i in units.get(&unit).into_iter().flatten() {
                if self.items[i].problem.is_some() {
                    continue;
                }
                self.items[i].problem = Some(problem.clone());
                changed = true;
                let files = self.items[i].files.iter();
                for &f in files.filter_map(|f| waiting.get(f)).flatten() {
                    let node = &self.files[f];
                    if let Some(&item) = node.items.first() {
                        let taken = Problem::NameTaken(name(&node.planned.to));
                        rejected.push((self.items[item].unit, taken));
                    }
                }
            }
        }
        changed
    }

    fn sidecar_conflict(
        &mut self,
        i: usize,
        leaving: &HashSet<PathBuf>,
        arriving: &HashMap<(PathBuf, String), Vec<usize>>,
    ) -> Option<Problem> {
        let Self { items, folders, .. } = self;
        let item = &items[i];
        let in_unit = |name: &str| {
            items
                .iter()
                .any(|o| o.unit == item.unit && o.dir == item.dir && o.old == name)
        };
        if item.shares_by_stem {
            let sidecar = folders.sidecars(&item.dir, &item.old);
            let sharer = folders
                .photos_like(&item.dir, &item.old)
                .into_iter()
                .find(|photo| !in_unit(photo));
            if let Some(photo) = sharer {
                return Some(Problem::SidecarShared {
                    sidecar: sidecar.by_stem.first().cloned().unwrap_or_default(),
                    photo,
                });
            }
        }
        // Another file must not adopt this photo's sidecar, or the reverse.
        let existing = folders.sidecars(&item.dir, &item.new);
        if let Some(taken) = existing
            .all()
            .find(|name| !leaves(leaving, &item.dir.join(name)))
        {
            return Some(Problem::SidecarTaken(taken.clone()));
        }
        if item.shares_by_stem {
            let sharer = folders
                .photos_like(&item.dir, &item.new)
                .into_iter()
                .find(|photo| !leaving.contains(&item.dir.join(photo)));
            let newcomer = arriving
                .get(&(item.dir.clone(), stem(&item.new)))
                .into_iter()
                .flatten()
                .find(|&&other| items[other].unit != item.unit)
                .map(|&other| items[other].new.clone());
            if let Some(photo) = sharer.or(newcomer) {
                let base = Path::new(&item.new).with_extension("xmp");
                return Some(Problem::SidecarShared {
                    sidecar: name(&base),
                    photo,
                });
            }
        }
        None
    }

    fn name_conflict(
        &self,
        i: usize,
        targets: &HashMap<(PathBuf, String), usize>,
        moving: &HashSet<AssetId>,
        rows: &Rows,
    ) -> Option<Problem> {
        let item = &self.items[i];
        for &f in &item.files {
            let node = &self.files[f];
            let to = name(&node.planned.to);
            if targets.get(&place(&node.planned.to)) > Some(&1) {
                return Some(Problem::DuplicateName(to));
            }
            match node.holder {
                Holder::Nobody => {}
                Holder::File(other) if self.is_active(other) => {}
                _ if node.planned.rows.is_empty() => return Some(Problem::SidecarTaken(to)),
                _ => return Some(Problem::NameTaken(to)),
            }
        }
        // A photo that is offline or missing still owns its catalog path.
        let photo = &self.files[item.files[0]].planned;
        photo
            .rows
            .iter()
            .flat_map(|(row, _)| rows.owners(&row.to))
            .any(|asset| !moving.contains(&asset))
            .then(|| Problem::CatalogConflict(item.new.clone()))
    }
}

/// Whether a file moves away in this batch. macOS finds it under other Unicode
/// forms of its name too, so a different spelling can be the same file.
fn leaves(leaving: &HashSet<PathBuf>, path: &Path) -> bool {
    leaving.contains(path)
        || leaving.iter().any(|from| {
            from.parent() == path.parent()
                && may_alias(from, path)
                && same_file(from, path).unwrap_or(false)
        })
}

/// Folder and folded filename.
fn place(path: &Path) -> (PathBuf, String) {
    (
        path.parent().map(Path::to_path_buf).unwrap_or_default(),
        folded(path.file_name().unwrap_or(OsStr::new(""))),
    )
}
