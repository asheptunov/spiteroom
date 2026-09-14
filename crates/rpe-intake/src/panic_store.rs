//! Bounded panic-log discovery and durable linkage to the submission spool.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{PanicCapture, Submission, SubmissionId, SubmissionKind, ValidationError};

const QUEUE_RECORD_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanicRecoveryPolicy {
    pub max_log_files: usize,
    pub max_log_bytes: u64,
    pub max_single_log_bytes: u64,
}

impl Default for PanicRecoveryPolicy {
    fn default() -> Self {
        Self {
            max_log_files: 16,
            max_log_bytes: 2 * 1024 * 1024,
            max_single_log_bytes: 128 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanicLog {
    pub file_name: String,
    pub capture: Option<PanicCapture>,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPanic {
    pub source_file: String,
    pub submission: Submission,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanicRecoverySnapshot {
    pub pending: Vec<PanicLog>,
    pub queued: Vec<QueuedPanic>,
    pub corrupt_queue_records: Vec<String>,
    pub pruned_logs: usize,
}

#[derive(Debug, Clone)]
pub struct PanicRecoveryStore {
    logs_dir: PathBuf,
    queue_dir: PathBuf,
    policy: PanicRecoveryPolicy,
}

impl PanicRecoveryStore {
    pub fn new(data_dir: impl Into<PathBuf>, policy: PanicRecoveryPolicy) -> Self {
        let data_dir = data_dir.into();
        Self {
            logs_dir: data_dir.join("logs"),
            queue_dir: data_dir.join("intake").join("panic-queue"),
            policy,
        }
    }

    pub fn logs_dir(&self) -> &Path {
        &self.logs_dir
    }

    pub fn queue_dir(&self) -> &Path {
        &self.queue_dir
    }

    pub fn recover(&self, now: DateTime<Utc>) -> Result<PanicRecoverySnapshot, PanicStoreError> {
        fs::create_dir_all(&self.logs_dir).map_err(|source| io_error(&self.logs_dir, source))?;
        fs::create_dir_all(&self.queue_dir).map_err(|source| io_error(&self.queue_dir, source))?;
        let pruned_logs = self.prune_logs()?;
        let (queued, corrupt_queue_records) = self.read_queue(now)?;
        let queued_sources = queued
            .iter()
            .map(|record| record.source_file.as_str())
            .collect::<BTreeSet<_>>();
        let mut pending = Vec::new();
        for path in self.pending_paths()? {
            let file_name = safe_file_name(&path)?.to_owned();
            if queued_sources.contains(file_name.as_str()) {
                continue;
            }
            let size = fs::metadata(&path)
                .map_err(|source| io_error(&path, source))?
                .len();
            let parsed = if size > self.policy.max_single_log_bytes {
                Err("panic log exceeds the local review limit".to_owned())
            } else {
                fs::read(&path)
                    .map_err(|source| io_error(&path, source))
                    .and_then(|bytes| {
                        serde_json::from_slice::<PanicCapture>(&bytes)
                            .map_err(|_| PanicStoreError::MalformedCapture)
                    })
                    .map_err(|error| error.to_string())
                    .and_then(|capture| {
                        capture.is_supported().then_some(capture).ok_or_else(|| {
                            "panic log is incomplete or belongs to an unsupported format".to_owned()
                        })
                    })
            };
            let (capture, problem) = match parsed {
                Ok(capture) => (Some(capture), None),
                Err(problem) => (None, Some(problem)),
            };
            pending.push(PanicLog {
                file_name,
                capture,
                problem,
            });
        }
        pending.sort_by(|left, right| right.file_name.cmp(&left.file_name));
        Ok(PanicRecoverySnapshot {
            pending,
            queued,
            corrupt_queue_records,
            pruned_logs,
        })
    }

    pub fn persist_queued(
        &self,
        source_file: &str,
        submission: &Submission,
        now: DateTime<Utc>,
    ) -> Result<(), PanicStoreError> {
        self.source_path(source_file)?;
        fs::create_dir_all(&self.queue_dir).map_err(|source| io_error(&self.queue_dir, source))?;
        let record = StoredQueuedPanic {
            record_version: QUEUE_RECORD_VERSION,
            source_file: source_file.to_owned(),
            submission_id: submission.submission_id,
            request_body: String::from_utf8(submission.to_json_bytes(now)?)
                .expect("serde_json emits UTF-8"),
        };
        let bytes = serde_json::to_vec(&record).map_err(PanicStoreError::Serialize)?;
        let existing = json_paths(&self.queue_dir)?;
        if existing.len() >= self.policy.max_log_files {
            return Err(PanicStoreError::QueueLimit);
        }
        let used = existing.into_iter().try_fold(0_u64, |total, path| {
            fs::metadata(&path)
                .map(|metadata| total.saturating_add(metadata.len()))
                .map_err(|source| io_error(&path, source))
        })?;
        if used.saturating_add(bytes.len() as u64) > self.policy.max_log_bytes {
            return Err(PanicStoreError::QueueLimit);
        }
        atomic_write(&self.queue_path(submission.submission_id), &bytes)
    }

    pub fn dismiss(&self, source_file: &str) -> Result<(), PanicStoreError> {
        self.move_source(source_file, "dismissed")
    }

    pub fn delete(&self, source_file: &str) -> Result<(), PanicStoreError> {
        let path = self.source_path(source_file)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(&path, source)),
        }
    }

    pub fn mark_delivered(
        &self,
        source_file: &str,
        submission_id: SubmissionId,
    ) -> Result<(), PanicStoreError> {
        self.move_source(source_file, "sent")?;
        let queue_path = self.queue_path(submission_id);
        match fs::remove_file(&queue_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(&queue_path, source)),
        }
    }

    pub fn release_queued(&self, submission_id: SubmissionId) -> Result<(), PanicStoreError> {
        let queue_path = self.queue_path(submission_id);
        match fs::remove_file(&queue_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(io_error(&queue_path, source)),
        }
    }

    fn read_queue(
        &self,
        now: DateTime<Utc>,
    ) -> Result<(Vec<QueuedPanic>, Vec<String>), PanicStoreError> {
        let mut queued = Vec::new();
        let mut corrupt = Vec::new();
        for path in json_paths(&self.queue_dir)? {
            let file_name = safe_file_name(&path)?.to_owned();
            let record = fs::read(&path)
                .map_err(|source| io_error(&path, source))
                .and_then(|bytes| {
                    serde_json::from_slice::<StoredQueuedPanic>(&bytes)
                        .map_err(PanicStoreError::Serialize)
                });
            match record.and_then(|record| record.load(now)) {
                Ok(record) => queued.push(record),
                Err(_) => corrupt.push(file_name),
            }
        }
        Ok((queued, corrupt))
    }

    fn pending_paths(&self) -> Result<Vec<PathBuf>, PanicStoreError> {
        let mut paths = fs::read_dir(&self.logs_dir)
            .map_err(|source| io_error(&self.logs_dir, source))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("panic-")
                            && (name.ends_with(".json") || name.ends_with(".log"))
                    })
            })
            .collect::<Vec<_>>();
        paths.sort();
        Ok(paths)
    }

    fn source_path(&self, source_file: &str) -> Result<PathBuf, PanicStoreError> {
        let path = Path::new(source_file);
        if path.file_name().and_then(|name| name.to_str()) != Some(source_file)
            || !source_file.starts_with("panic-")
            || !(source_file.ends_with(".json") || source_file.ends_with(".log"))
        {
            return Err(PanicStoreError::UnsafeFileName);
        }
        Ok(self.logs_dir.join(source_file))
    }

    fn move_source(&self, source_file: &str, extension: &str) -> Result<(), PanicStoreError> {
        let source = self.source_path(source_file)?;
        if !source.exists() {
            return Ok(());
        }
        let target = source.with_extension(extension);
        fs::rename(&source, &target).map_err(|error| io_error(&target, error))
    }

    fn queue_path(&self, id: SubmissionId) -> PathBuf {
        self.queue_dir.join(format!("{id}.json"))
    }

    fn prune_logs(&self) -> Result<usize, PanicStoreError> {
        let mut files = fs::read_dir(&self.logs_dir)
            .map_err(|source| io_error(&self.logs_dir, source))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("panic-"))
            })
            .map(|path| {
                let size = fs::metadata(&path)
                    .map(|metadata| metadata.len())
                    .unwrap_or(u64::MAX);
                (path, size)
            })
            .collect::<Vec<_>>();
        files.sort_by(|left, right| right.0.cmp(&left.0));
        let mut total = 0_u64;
        let mut pruned = 0;
        for (index, (path, size)) in files.into_iter().enumerate() {
            total = total.saturating_add(size);
            if index >= self.policy.max_log_files || total > self.policy.max_log_bytes {
                fs::remove_file(&path).map_err(|source| io_error(&path, source))?;
                pruned += 1;
            }
        }
        Ok(pruned)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredQueuedPanic {
    record_version: u8,
    source_file: String,
    submission_id: SubmissionId,
    request_body: String,
}

impl StoredQueuedPanic {
    fn load(self, now: DateTime<Utc>) -> Result<QueuedPanic, PanicStoreError> {
        if self.record_version != QUEUE_RECORD_VERSION {
            return Err(PanicStoreError::UnsupportedQueueRecord);
        }
        let submission = Submission::from_json(self.request_body.as_bytes(), now)?;
        if submission.submission_id != self.submission_id
            || submission.kind != SubmissionKind::PanicReport
        {
            return Err(PanicStoreError::MismatchedQueueRecord);
        }
        Ok(QueuedPanic {
            source_file: self.source_file,
            submission,
        })
    }
}

#[derive(Debug, Error)]
pub enum PanicStoreError {
    #[error("panic recovery I/O failed at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("panic recovery JSON is invalid: {0}")]
    Serialize(serde_json::Error),
    #[error("panic submission is invalid: {0}")]
    InvalidSubmission(#[from] ValidationError),
    #[error("panic capture is malformed")]
    MalformedCapture,
    #[error("panic recovery file name is unsafe")]
    UnsafeFileName,
    #[error("panic queue record version is unsupported")]
    UnsupportedQueueRecord,
    #[error("panic queue record identity does not match its request")]
    MismatchedQueueRecord,
    #[error("panic delivery queue reached its local storage limit")]
    QueueLimit,
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), PanicStoreError> {
    let parent = path.parent().ok_or(PanicStoreError::UnsafeFileName)?;
    let temporary = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|source| io_error(&temporary, source))?;
    if let Err(source) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&temporary);
        return Err(io_error(&temporary, source));
    }
    drop(file);
    fs::rename(&temporary, path).map_err(|source| io_error(path, source))
}

fn json_paths(root: &Path) -> Result<Vec<PathBuf>, PanicStoreError> {
    let mut paths = fs::read_dir(root)
        .map_err(|source| io_error(root, source))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn safe_file_name(path: &Path) -> Result<&str, PanicStoreError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or(PanicStoreError::UnsafeFileName)
}

fn io_error(path: &Path, source: std::io::Error) -> PanicStoreError {
    PanicStoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}
