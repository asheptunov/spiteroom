//! Renaming catalogued photos together with their XMP sidecars.
//!
//! [`rename`] splits a batch into groups that must succeed or fail together: a
//! photo and its sidecar, or photos that swap names. Each group records its
//! intent in a file beside the catalog before the first move, holds the catalog's
//! write lock while files move, and then commits the new paths. Opening a catalog
//! calls [`recover`], which finishes or undoes interrupted groups.
//!
//! The record is a file and not a table, so the catalog format is unchanged and
//! restoring a catalog backup neither loses nor revives an unfinished rename.

mod group;
mod journal;
mod locate;
mod order;
pub mod organize;
mod plan;
pub mod private_copy;
mod problem;
mod rows;
mod settle;
pub(crate) mod sidecar;

pub use journal::journal_dir;
pub use problem::{Failure, Problem};

use crate::{file_ops::FileIdentity, Catalog};
use group::Observer;
use journal::Journal;
use settle::Settled;
use std::path::{Path, PathBuf};

/// One photo to rename in its current folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    from: PathBuf,
    name: String,
    /// What must be at `from`. Undo sets it.
    expected: Option<FileIdentity>,
}

impl Request {
    /// Rename the photo at `path`, as the catalog spells it, and keep its
    /// extension.
    pub fn with_stem(path: &Path, stem: &str) -> Result<Self, Problem> {
        let mut name = problem::valid_stem(stem)?.to_owned();
        if let Some(extension) = path.extension() {
            name.push('.');
            name.push_str(extension.to_str().ok_or(Problem::InvalidName)?);
        }
        Ok(Self {
            from: path.into(),
            name,
            expected: None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Rename photos whose contents changed since import. By default they are
    /// refused, because the file may be a different photo.
    pub allow_changed: bool,
}

/// A finished rename, as [`undo`] needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub from: PathBuf,
    pub to: PathBuf,
    identity: FileIdentity,
}

/// A rename that could not be finished or undone yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// Identifies the rename for [`dismiss`].
    pub id: String,
    /// Old and new paths, the photos first.
    pub files: Vec<(PathBuf, PathBuf)>,
    pub problem: Problem,
}

/// What happened to each photo of a batch.
#[derive(Debug, Default)]
#[must_use]
pub struct Outcome {
    pub renamed: Vec<Renamed>,
    /// These kept their names.
    pub failed: Vec<Failure>,
    /// Not started, because the caller cancelled.
    pub cancelled: Vec<PathBuf>,
    pub pending: Vec<Pending>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// What [`recover`] did with interrupted renames.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovery {
    pub finished: Vec<(PathBuf, PathBuf)>,
    pub undone: Vec<(PathBuf, PathBuf)>,
    /// Files that something else replaced or removed meanwhile.
    pub lost: Vec<PathBuf>,
    pub pending: Vec<Pending>,
}

impl Recovery {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Check a batch without changing anything. An empty list means that [`rename`]
/// will try every photo.
pub fn check(catalog: &Catalog, requests: &[Request]) -> Result<Vec<Failure>, Problem> {
    Ok(plan::plan(catalog, requests)?.failed)
}

/// Rename every photo that can be renamed safely.
///
/// `progress` runs before each group and returns `false` to cancel the rest.
/// Groups that already finished keep their new names.
pub fn rename(
    catalog: &Catalog,
    requests: &[Request],
    options: Options,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Outcome, Problem> {
    rename_observed(catalog, requests, options, progress, &mut |_| Ok(()))
}

/// Give photos their old names back. Undo the result to redo the rename.
///
/// A photo that was moved, replaced or renamed again since is reported as failed,
/// and the others are still undone.
pub fn undo(
    catalog: &Catalog,
    renamed: &[Renamed],
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Outcome, Problem> {
    let requests: Vec<_> = renamed
        .iter()
        .filter_map(|r| {
            Some(Request {
                from: r.to.clone(),
                name: r.from.file_name()?.to_str()?.to_owned(),
                expected: Some(r.identity.clone()),
            })
        })
        .collect();
    rename(catalog, &requests, Options::default(), progress)
}

fn rename_observed(
    catalog: &Catalog,
    requests: &[Request],
    options: Options,
    progress: &mut dyn FnMut(Progress) -> bool,
    observe: &mut Observer<'_>,
) -> Result<Outcome, Problem> {
    let plan = plan::plan(catalog, requests)?;
    let mut outcome = Outcome {
        failed: plan.failed,
        ..Outcome::default()
    };
    let total = plan.groups.iter().map(|g| g.photos().len()).sum();
    let mut done = 0;
    let mut groups = plan.groups.into_iter();
    while let Some(group) = groups.next() {
        let photos = group.photos();
        if !progress(Progress { done, total }) {
            outcome.cancelled = photos;
            outcome.cancelled.extend(groups.flat_map(|g| g.photos()));
            return Ok(outcome);
        }
        done += photos.len();
        match group::run(catalog, group, options, observe) {
            Ok(renamed) => outcome.renamed.extend(renamed),
            Err(group::Failed::Refused(problem)) => {
                outcome
                    .failed
                    .extend(photos.into_iter().map(|path| Failure {
                        path,
                        problem: problem.clone(),
                    }));
            }
            Err(group::Failed::Pending(pending)) => outcome.pending.push(pending),
            Err(group::Failed::Stopped) => return Err(Problem::Failed("stopped".into())),
        }
    }
    progress(Progress { done, total });
    Ok(outcome)
}

/// Finish or undo every interrupted rename of this catalog.
///
/// Opening a catalog does this. Call it again after reconnecting a drive.
pub fn recover(catalog: &Catalog) -> Recovery {
    recover_observed(catalog, &mut |_| Ok(()))
}

fn recover_observed(catalog: &Catalog, observe: &mut Observer<'_>) -> Recovery {
    let mut recovery = Recovery::default();
    for (id, journal) in Journal::unfinished(catalog) {
        let (files, result) = match journal {
            Ok(journal) => (
                journal.record.renames(),
                settle::settle(catalog, &journal, true, observe),
            ),
            Err(problem) => (Vec::new(), Err(problem)),
        };
        match result {
            Ok(Settled::New { lost }) => {
                recovery.finished.extend(files);
                recovery.lost.extend(lost);
            }
            Ok(Settled::Old { lost }) => {
                recovery.undone.extend(files);
                recovery.lost.extend(lost);
            }
            Ok(Settled::Gone) => {}
            Err(problem) => recovery.pending.push(Pending { id, files, problem }),
        }
    }
    recovery
}

/// Stop tracking an interrupted rename. Files and catalog are left as they are.
pub fn dismiss(catalog: &Catalog, id: &str) -> std::io::Result<()> {
    journal::remove(catalog, id)
}

#[cfg(test)]
#[path = "rename_fault_tests.rs"]
mod fault_tests;
