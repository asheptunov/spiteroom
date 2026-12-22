//! Checking a batch and splitting it into groups. Nothing here changes a file.
mod conflicts;

use super::{
    group::{Group, Planned},
    journal::Journal,
    order,
    problem::{name, Failure, Problem},
    rows::Rows,
    settle::may_alias,
    sidecar::Folders,
    Request,
};
use crate::{
    file_ops::{folded, same_file, FileIdentity},
    Catalog,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

pub(super) struct Plan {
    /// In an order where each name is free by the time it is needed.
    pub groups: Vec<Group>,
    pub failed: Vec<Failure>,
}

/// One requested photo.
struct Item {
    /// As requested, for reports.
    path: PathBuf,
    dir: PathBuf,
    old: String,
    new: String,
    /// The photo first, then its sidecars, as indices into `Batch::files`.
    files: Vec<usize>,
    /// Whether it brings a sidecar that a photo with another extension could use.
    shares_by_stem: bool,
    /// Items with the same unit share a sidecar and must move together.
    unit: usize,
    problem: Option<Problem>,
}

struct Node {
    planned: Planned,
    items: Vec<usize>,
    /// What holds the new name now.
    holder: Holder,
}

enum Holder {
    Nobody,
    /// Another file of the batch.
    File(usize),
    Someone,
}

#[derive(Default)]
struct Batch {
    items: Vec<Item>,
    files: Vec<Node>,
    folders: Folders,
}

pub(super) fn plan(catalog: &Catalog, requests: &[Request]) -> Result<Plan, Problem> {
    let rows = Rows::load(catalog)?;
    let unfinished: HashSet<PathBuf> = Journal::unfinished(catalog)
        .into_iter()
        .filter_map(|(_, journal)| journal.ok())
        .flat_map(|journal| journal.record.renames())
        .flat_map(|(from, to)| [from, to])
        .collect();
    let mut batch = Batch::default();
    let mut failed = Vec::new();
    let mut names: HashMap<&Path, HashSet<&str>> = HashMap::new();
    for request in requests {
        let names = names.entry(&request.from).or_default();
        names.insert(&request.name);
    }
    for request in requests {
        // Selecting several frames of one file requests it more than once.
        let result = match names.remove(request.from.as_path()) {
            None => continue,
            Some(names) if names.len() > 1 => Err(Problem::TwoNames(name(&request.from))),
            Some(_) => batch.add(request, &rows, &unfinished),
        };
        if let Err(problem) = result {
            failed.push(Failure {
                path: request.from.clone(),
                problem,
            });
        }
    }
    batch.share_sidecars();
    batch.find_holders();
    while batch.reject_conflicts(&rows) {}
    let groups = batch.groups();
    failed.extend(batch.items.into_iter().filter_map(|item| {
        Some(Failure {
            path: item.path,
            problem: item.problem?,
        })
    }));
    Ok(Plan { groups, failed })
}

impl Batch {
    fn add(
        &mut self,
        request: &Request,
        rows: &Rows,
        unfinished: &HashSet<PathBuf>,
    ) -> Result<(), Problem> {
        let old = name(&request.from);
        if rows.at(&request.from).is_empty() {
            return Err(Problem::NotInCatalog(old));
        }
        let from = std::path::absolute(&request.from)
            .map_err(|e| Problem::Failed(format!("{old}: {e}")))?;
        let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
        let to = dir.join(&request.name);
        if unfinished.contains(&from) || unfinished.contains(&to) {
            return Err(Problem::Unfinished(old));
        }
        if let Err(error) = FileIdentity::read(&from) {
            return Err(if std::fs::metadata(&dir).is_err() {
                Problem::Unreachable(old)
            } else if error.kind() == std::io::ErrorKind::NotFound {
                Problem::Missing(old)
            } else {
                Problem::Failed(error.to_string())
            });
        }
        if to == from {
            return Ok(());
        }
        let sidecars = self.folders.sidecars(&dir, &old);
        let shares_by_stem = !sidecars.by_stem.is_empty();
        let renamed = sidecars.renamed(&old, &request.name)?;
        let index = self.items.len();
        let photo = Planned {
            rows: rows.renamed(&request.from, &from, &request.name),
            from,
            to,
            expected: request.expected.clone(),
        };
        let mut files = vec![self.add_file(photo, index)];
        for (old, new) in renamed {
            let sidecar = Planned {
                from: dir.join(old),
                to: dir.join(new),
                rows: Vec::new(),
                expected: None,
            };
            if sidecar.from != sidecar.to {
                files.push(self.add_file(sidecar, index));
            }
        }
        self.items.push(Item {
            path: request.from.clone(),
            dir,
            old,
            new: request.name.clone(),
            files,
            shares_by_stem,
            unit: index,
            problem: None,
        });
        Ok(())
    }

    fn add_file(&mut self, planned: Planned, item: usize) -> usize {
        self.files.push(Node {
            planned,
            items: vec![item],
            holder: Holder::Nobody,
        });
        self.files.len() - 1
    }

    /// Put photos that share a sidecar in one unit if they keep a common name.
    fn share_sidecars(&mut self) {
        let mut sidecars: HashMap<PathBuf, usize> = HashMap::new();
        for i in 0..self.items.len() {
            for f in self.items[i].files.clone().into_iter().skip(1) {
                let Planned { from, to, .. } = &self.files[f].planned;
                let Some(&shared) = sidecars.get(from) else {
                    sidecars.insert(from.clone(), f);
                    continue;
                };
                let other = self.files[shared].items[0];
                if self.files[shared].planned.to != *to {
                    let problem = Problem::SidecarShared {
                        sidecar: name(from),
                        photo: self.items[other].old.clone(),
                    };
                    self.items[i].problem = Some(problem);
                    continue;
                }
                self.files[shared].items.push(i);
                self.files[f].items.clear();
                self.items[i].files.retain(|&x| x != f);
                self.items[i].files.push(shared);
                let (old, unit) = (self.items[i].unit, self.items[other].unit);
                for item in self.items.iter_mut().filter(|item| item.unit == old) {
                    item.unit = unit;
                }
            }
        }
    }

    fn find_holders(&mut self) {
        let mut by_dir: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (f, node) in self.files.iter().enumerate() {
            if !node.items.is_empty() {
                let dir = node.planned.from.parent().unwrap_or(Path::new(""));
                by_dir.entry(dir.into()).or_default().push(f);
            }
        }
        for siblings in by_dir.values() {
            let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
            let mut unicode = Vec::new();
            for &f in siblings {
                let from = self.files[f].planned.from.file_name().unwrap_or_default();
                by_name.entry(folded(from)).or_default().push(f);
                if !from.to_string_lossy().is_ascii() {
                    unicode.push(f);
                }
            }
            for &f in siblings {
                let Planned { from, to, .. } = &self.files[f].planned;
                let taken = std::fs::symlink_metadata(to).is_ok()
                    && !(may_alias(from, to) && same_file(from, to).unwrap_or(false));
                if !taken {
                    continue;
                }
                let similar = by_name
                    .get(&folded(to.file_name().unwrap_or_default()))
                    .into_iter()
                    .flatten()
                    .chain(&unicode);
                let holder = similar.copied().find(|&other| {
                    let path = &self.files[other].planned.from;
                    other != f && may_alias(path, to) && same_file(path, to).unwrap_or(false)
                });
                self.files[f].holder = holder.map_or(Holder::Someone, Holder::File);
            }
        }
    }

    fn groups(&self) -> Vec<Group> {
        let mut units: HashMap<usize, Vec<usize>> = HashMap::new();
        for (f, node) in self.files.iter().enumerate() {
            if self.is_active(f) {
                let unit = self.items[node.items[0]].unit;
                units.entry(unit).or_default().push(f);
            }
        }
        let mut units: Vec<(usize, Vec<usize>)> = units.into_iter().collect();
        units.sort_unstable();
        let index: HashMap<usize, usize> = units
            .iter()
            .enumerate()
            .flat_map(|(u, (_, files))| files.iter().map(move |&f| (f, u)))
            .collect();
        let needs: Vec<Vec<usize>> = units
            .iter()
            .map(|(_, files)| {
                files
                    .iter()
                    .filter_map(|&f| match self.files[f].holder {
                        Holder::File(other) => index.get(&other).copied(),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        order::components(&needs)
            .into_iter()
            .map(|component| Group {
                files: component
                    .into_iter()
                    .flat_map(|u| &units[u].1)
                    .map(|&f| self.files[f].planned.clone())
                    .collect(),
            })
            .collect()
    }
}
