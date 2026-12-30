//! Running one group of renames that succeed or fail together.
use super::{
    journal::{File, Journal, Record, Row},
    problem::{name, Problem},
    settle::{converge, lock, settle, write_rows, Settled, Side},
    Options, Pending, Renamed,
};
use crate::{file_ops::FileIdentity, Catalog};
use std::{
    hash::{BuildHasher, Hasher, RandomState},
    path::PathBuf,
};

/// Where a rename can be interrupted. Tests stop or fail at each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    BeforeRecord,
    AfterRecord,
    Locked,
    BeforeMove,
    AfterMove,
    BeforeCommit,
    AfterCommit,
    AfterClear,
}

pub(super) type Observer<'a> = dyn FnMut(Step) -> Result<(), Fault> + 'a;

/// Only tests create `Stop`, which acts like a killed process: no cleanup runs.
#[derive(Debug)]
pub(super) enum Fault {
    #[cfg_attr(not(test), allow(dead_code))]
    Stop,
    Fail(Problem),
}

impl Fault {
    pub fn into_problem(self) -> Problem {
        match self {
            Self::Stop => Problem::Failed("stopped".into()),
            Self::Fail(problem) => problem,
        }
    }
}

impl From<Problem> for Fault {
    fn from(problem: Problem) -> Self {
        Self::Fail(problem)
    }
}

impl From<rusqlite::Error> for Fault {
    fn from(error: rusqlite::Error) -> Self {
        Self::Fail(error.into())
    }
}

pub(super) enum Failed {
    /// Every file and row is as it was.
    Refused(Problem),
    Pending(Pending),
    Stopped,
}

#[derive(Debug, Clone)]
pub(super) struct Planned {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Rows and the content hash each was imported with. Empty for a sidecar.
    pub rows: Vec<(Row, String)>,
    pub expected: Option<FileIdentity>,
}

#[derive(Debug, Default)]
pub(super) struct Group {
    pub files: Vec<Planned>,
}

impl Group {
    /// Paths as the catalog spells them.
    pub fn photos(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter_map(|f| f.rows.first())
            .map(|(row, _)| PathBuf::from(&row.from))
            .collect()
    }
}

pub(super) fn run(
    catalog: &Catalog,
    group: Group,
    options: Options,
    observe: &mut Observer<'_>,
) -> Result<Vec<Renamed>, Failed> {
    let refuse = |fault: Fault| match fault {
        Fault::Stop => Failed::Stopped,
        Fault::Fail(problem) => Failed::Refused(problem),
    };
    // Reading whole photos is slow, so it happens before taking the lock.
    let files = identify(group, options).map_err(Failed::Refused)?;
    let renamed = files
        .iter()
        .filter_map(|f| {
            let row = f.rows.first()?;
            Some(Renamed {
                from: PathBuf::from(&row.from),
                to: PathBuf::from(&row.to),
                identity: f.identity.clone(),
            })
        })
        .collect();
    observe(Step::BeforeRecord).map_err(refuse)?;
    let journal = Journal::write(catalog, Record::new(files)).map_err(|e| {
        Failed::Refused(Problem::Failed(format!("The rename could not start: {e}")))
    })?;
    match apply(catalog, &journal, observe) {
        Ok(()) => {
            // The commit is on disk by now only because the connection keeps SQLite's
            // default, synchronous=FULL. A test holds every connection to that.
            // A record that cannot be deleted now is cleared on the next open,
            // because the files and the catalog already agree.
            let _ = journal.clear();
            match observe(Step::AfterClear) {
                Err(Fault::Stop) => Err(Failed::Stopped),
                _ => Ok(renamed),
            }
        }
        Err(Fault::Stop) => Err(Failed::Stopped),
        Err(Fault::Fail(problem)) => match settle(catalog, &journal, false, observe) {
            Ok(Settled::New { .. }) => Ok(renamed),
            Ok(Settled::Old { .. } | Settled::Gone) => Err(Failed::Refused(problem)),
            Err(_) => Err(Failed::Pending(Pending {
                id: journal.id(),
                files: journal.record.renames(),
                problem,
            })),
        },
    }
}

fn identify(group: Group, options: Options) -> Result<Vec<File>, Problem> {
    let tag = RandomState::new().build_hasher().finish();
    let mut files = Vec::new();
    for (i, planned) in group.files.into_iter().enumerate() {
        let file = name(&planned.from);
        let identity = FileIdentity::read_with_hash(&planned.from).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Problem::Missing(file.clone())
            } else if FileIdentity::read(&planned.from).is_ok() {
                Problem::InUse(file.clone())
            } else {
                Problem::Failed(error.to_string())
            }
        })?;
        match &planned.expected {
            Some(expected)
                if !expected.is_same_object(&identity)
                    && expected.sha256() != identity.sha256() =>
            {
                return Err(Problem::ChangedSinceRename(file));
            }
            None if !options.allow_changed
                && planned
                    .rows
                    .iter()
                    .any(|(_, hash)| Some(hash.as_str()) != identity.sha256()) =>
            {
                return Err(Problem::ChangedSinceImport(file));
            }
            _ => {}
        }
        // Without a photo extension, an import running now skips this name.
        let aside = format!("{}rename-{tag:016x}-{i}", rpe_core::brand::PRIVATE_PREFIX);
        files.push(File {
            aside: planned.from.with_file_name(aside),
            from: planned.from,
            to: planned.to,
            identity,
            rows: planned.rows.into_iter().map(|(row, _)| row).collect(),
        });
    }
    Ok(files)
}

fn apply(catalog: &Catalog, journal: &Journal, observe: &mut Observer<'_>) -> Result<(), Fault> {
    observe(Step::AfterRecord)?;
    let tx = lock(catalog)?;
    observe(Step::Locked)?;
    let files = &journal.record.files;
    let unchanged = files.iter().flat_map(|f| &f.rows).all(|row| {
        tx.query_row(
            "SELECT path = ?2 FROM assets WHERE id = ?1",
            rusqlite::params![row.asset, row.from],
            |r| r.get(0),
        )
        .unwrap_or(false)
    });
    if !journal.is_current() || !unchanged {
        return Err(Problem::ChangedMeanwhile(name(&files[0].from)).into());
    }
    let mut at: Vec<_> = files.iter().map(|f| Some(f.from.clone())).collect();
    super::organize::validate(&tx, files, false)?;
    converge(files, &mut at, Side::New, observe)?;
    write_rows(&tx, files, &at)?;
    observe(Step::BeforeCommit)?;
    tx.commit()?;
    observe(Step::AfterCommit)
}
