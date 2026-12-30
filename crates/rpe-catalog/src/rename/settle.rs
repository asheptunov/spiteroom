//! Bringing the files and catalog rows of one group into agreement.
use super::{
    group::{Fault, Observer, Step},
    journal::{File, Journal},
    locate::{inspect, is_listed, Found, Spot},
    problem::{name, Problem},
};
use crate::{
    file_ops::{folded, rename_noreplace, same_file, FileIdentity},
    Catalog,
};
use rusqlite::{params, Transaction, TransactionBehavior};
use std::path::{Path, PathBuf};

pub(super) enum Settled {
    New {
        lost: Vec<PathBuf>,
    },
    Old {
        lost: Vec<PathBuf>,
    },
    /// Another window undid this group and removed the record.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Old,
    New,
}

impl Side {
    fn path(self, file: &File) -> &Path {
        match self {
            Self::Old => &file.from,
            Self::New => &file.to,
        }
    }
}

/// Start the write transaction that keeps every other window from renaming or
/// recovering. On macOS, also make the commit survive a power failure, because
/// the record is deleted right after it.
pub(super) fn lock(catalog: &Catalog) -> Result<Transaction<'_>, Problem> {
    catalog.conn.pragma_update(None, "fullfsync", true)?;
    Ok(Transaction::new_unchecked(
        &catalog.conn,
        TransactionBehavior::Immediate,
    )?)
}

/// Move every file of the group to one side and commit matching paths.
///
/// Tries the preferred side first and the other one if that fails. If neither
/// works, the catalog records where each file is now, the record stays, and the
/// problem is returned.
pub(super) fn settle(
    catalog: &Catalog,
    journal: &Journal,
    finish: bool,
    observe: &mut Observer<'_>,
) -> Result<Settled, Problem> {
    let tx = lock(catalog)?;
    let files = &journal.record.files;
    if !journal.is_current() {
        return Ok(if is_committed(&tx, files) {
            Settled::New { lost: Vec::new() }
        } else {
            Settled::Gone
        });
    }
    super::organize::validate(&tx, files, true)?;
    let mut found = Found::locate(files)?;
    if !found.lost.is_empty() && files.iter().any(|f| f.from.parent() != f.to.parent()) {
        return Err(Problem::ChangedMeanwhile(name(&found.lost[0])));
    }
    if files
        .iter()
        .all(|f| !f.from.exists() && !f.to.exists() && !f.aside.exists())
    {
        // Possibly a drive whose empty mount folder is still there.
        return Err(Problem::Missing(name(&files[0].from)));
    }
    // If something replaced a file under its old name, such as an editor saving
    // a sidecar, the others should go back to it.
    let first = if is_committed(&tx, files) || finish && !found.replaced_at_old_name {
        Side::New
    } else {
        Side::Old
    };
    let second = match first {
        Side::New => Side::Old,
        Side::Old => Side::New,
    };
    let mut problem = None;
    for side in [first, second] {
        let agreed = converge(files, &mut found.at, side, observe)
            .and_then(|()| write_rows(&tx, files, &found.at).map_err(Fault::Fail));
        match agreed {
            Ok(()) => {
                commit(tx, observe)?;
                let _ = journal.clear();
                let lost = found.lost;
                return Ok(match side {
                    Side::New => Settled::New { lost },
                    Side::Old => Settled::Old { lost },
                });
            }
            Err(Fault::Stop) => return Err(Fault::Stop.into_problem()),
            Err(Fault::Fail(p)) => problem = problem.or(Some(p)),
        }
    }
    // Never leave the catalog pointing at another photo that took the name.
    write_rows(&tx, files, &found.at)?;
    commit(tx, observe)?;
    Err(problem.unwrap_or(Problem::Missing(name(&files[0].from))))
}

fn is_committed(tx: &Transaction, files: &[File]) -> bool {
    files
        .iter()
        .flat_map(|f| &f.rows)
        .filter(|r| r.from != r.to)
        .any(|row| {
            tx.query_row(
                "SELECT path = ?2 FROM assets WHERE id = ?1",
                params![row.asset, row.to],
                |r| r.get(0),
            )
            .unwrap_or(false)
        })
}

fn commit(tx: Transaction, observe: &mut Observer<'_>) -> Result<(), Problem> {
    observe(Step::BeforeCommit).map_err(Fault::into_problem)?;
    tx.commit()?;
    observe(Step::AfterCommit).map_err(Fault::into_problem)
}

/// Move files to `side`, one at a time. `at` is always each file's real place.
pub(super) fn converge(
    files: &[File],
    at: &mut [Option<PathBuf>],
    side: Side,
    observe: &mut Observer<'_>,
) -> Result<(), Fault> {
    loop {
        let waiting: Vec<usize> = (0..files.len())
            .filter(|&i| at[i].as_deref().is_some_and(|p| p != side.path(&files[i])))
            .collect();
        let Some(&first) = waiting.first() else {
            return Ok(());
        };
        // A target held by a file of this group that still has to move is not a
        // collision yet.
        let blocked = |i: usize| {
            let target = side.path(&files[i]);
            waiting.iter().filter(|&&other| other != i).any(|&other| {
                at[other]
                    .as_deref()
                    .is_some_and(|p| may_alias(p, target) && same_file(p, target).unwrap_or(false))
            })
        };
        let (i, target) = match waiting.iter().find(|&&i| !blocked(i)) {
            Some(&i) => (i, side.path(&files[i])),
            // Every target is held by another file, so the names form a cycle.
            None => (first, files[first].aside.as_path()),
        };
        let from = at[i].clone().unwrap_or_default();
        observe(Step::BeforeMove)?;
        // A writer can replace the contents in place while the journal is
        // being synced. File identity alone cannot detect that change.
        if from.parent() != target.parent()
            && crate::file_ops::FileIdentity::read_with_hash(&from)
                .map(|actual| actual.sha256() != files[i].identity.sha256())
                .unwrap_or(true)
        {
            return Err(Problem::ChangedMeanwhile(name(&from)).into());
        }
        move_file(&files[i].identity, &from, target)?;
        at[i] = Some(target.into());
        observe(Step::AfterMove)?;
        // exFAT on Windows accepts a change of letter case and keeps the old
        // spelling. Going through the recorded temporary name changes it.
        let aside = &files[i].aside;
        if target != aside && may_alias(&from, target) && is_listed(&from) && !is_listed(target) {
            observe(Step::BeforeMove)?;
            move_file(&files[i].identity, &from, aside)?;
            at[i] = Some(aside.clone());
            observe(Step::AfterMove)?;
        }
    }
}

/// Whether a filesystem could treat two names in one folder as the same. This
/// only avoids comparing every pair of files.
pub(super) fn may_alias(a: &Path, b: &Path) -> bool {
    let (Some(x), Some(y)) = (a.file_name(), b.file_name()) else {
        return false;
    };
    folded(x) == folded(y) || !x.to_string_lossy().is_ascii() && !y.to_string_lossy().is_ascii()
}

fn move_file(identity: &FileIdentity, from: &Path, to: &Path) -> Result<(), Problem> {
    let recognized = |path: &Path| match inspect(identity, path) {
        Spot::Object | Spot::Contents => Ok(()),
        Spot::Unknown(problem) => Err(problem),
        Spot::Absent => Err(Problem::Missing(name(path))),
        Spot::Other => Err(Problem::ChangedMeanwhile(name(path))),
    };
    recognized(from)?;
    rename_noreplace(from, to).map_err(Problem::from_rename)?;
    // Another application may have swapped the file between check and rename.
    if let Err(problem) = recognized(to) {
        rename_noreplace(to, from).map_err(Problem::from_rename)?;
        return Err(problem);
    }
    Ok(())
}

/// Point the catalog at each file's place, or change nothing on an error. Rows
/// that no longer use any of the group's names were removed or relinked, so they
/// are left alone.
pub(super) fn write_rows(
    tx: &Transaction,
    files: &[File],
    at: &[Option<PathBuf>],
) -> Result<(), Problem> {
    tx.execute_batch("SAVEPOINT rename_rows")?;
    let result = update_rows(tx, files, at).and_then(|()| super::organize::record(tx, files, at));
    if result.is_err() {
        tx.execute_batch("ROLLBACK TO rename_rows")?;
    }
    tx.execute_batch("RELEASE rename_rows")?;
    result
}

fn update_rows(tx: &Transaction, files: &[File], at: &[Option<PathBuf>]) -> Result<(), Problem> {
    let mut updates = Vec::new();
    for (file, place) in files.iter().zip(at) {
        let Some(place) = place else { continue };
        for row in &file.rows {
            let aside = beside(&row.from, &name(&file.aside));
            let target = if *place == file.to {
                &row.to
            } else if *place == file.from {
                &row.from
            } else {
                &aside
            };
            // Two photos may swap names, and each name must be free before it is
            // used. No real path starts with a colon and an id.
            let changed = tx.execute(
                "UPDATE assets SET path = ':' || id WHERE id = ?1 AND path IN (?2, ?3, ?4)",
                params![row.asset, row.from, row.to, aside],
            )?;
            if changed == 1 {
                updates.push((row.asset, target.clone(), name(place)));
            }
        }
    }
    for (asset, path, filename) in updates {
        tx.execute(
            "UPDATE assets SET path = ?2, filename = ?3, missing = 0 WHERE id = ?1",
            params![asset, path, filename],
        )
        .map_err(|error| match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::ConstraintViolation) => Problem::CatalogConflict(filename),
            _ => error.into(),
        })?;
    }
    Ok(())
}

/// `path` with another filename, keeping the folder as the catalog spells it.
pub(super) fn beside(path: &str, filename: &str) -> String {
    Path::new(path)
        .with_file_name(filename)
        .to_string_lossy()
        .into_owned()
}
