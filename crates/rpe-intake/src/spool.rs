use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::contract::{RouteClass, Submission, SubmissionId, SubmissionKind, ValidationError};

const SPOOL_RECORD_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpoolPolicy {
    pub max_items: usize,
    pub max_disk_bytes: u64,
    pub max_age: Duration,
}

impl Default for SpoolPolicy {
    fn default() -> Self {
        Self {
            max_items: 64,
            max_disk_bytes: 32 * 1024 * 1024,
            max_age: Duration::days(30),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum QueueEntryStatus {
    Pending,
    PermanentlyFailed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEntry {
    pub submission_id: SubmissionId,
    pub kind: SubmissionKind,
    pub status: QueueEntryStatus,
    pub attempts: u32,
    pub enqueued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub next_attempt_at: DateTime<Utc>,
    pub request_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorruptEntry {
    pub file_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueueState {
    pub entries: Vec<QueueEntry>,
    pub corrupt: Vec<CorruptEntry>,
    pub expired: Vec<SubmissionId>,
}

#[derive(Debug, Error)]
pub enum SpoolError {
    #[error("spool I/O failed at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("submission is not valid: {0}")]
    InvalidSubmission(#[from] ValidationError),
    #[error("spool contains the maximum of {0} submissions")]
    ItemLimit(usize),
    #[error("spool would exceed its {0}-byte disk bound")]
    ByteLimit(u64),
    #[error("submission ID already exists with different request bytes")]
    IdCollision,
    #[error("submission {0} is not queued")]
    NotFound(SubmissionId),
    #[error("unsafe corrupt-entry file name")]
    UnsafeFileName,
    #[error("spool record cannot be serialized: {0}")]
    Serialize(serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredQueueItem {
    record_version: u8,
    generation: u64,
    pub(crate) submission_id: SubmissionId,
    pub(crate) route_class: RouteClass,
    pub(crate) request_body: String,
    pub(crate) enqueued_at: DateTime<Utc>,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) attempts: u32,
    pub(crate) next_attempt_at: DateTime<Utc>,
    pub(crate) status: QueueEntryStatus,
}

impl StoredQueueItem {
    pub(crate) fn set_retry(
        &mut self,
        attempts: u32,
        next_attempt_at: DateTime<Utc>,
        status: QueueEntryStatus,
    ) {
        self.attempts = attempts;
        self.next_attempt_at = next_attempt_at;
        self.status = status;
        self.generation = self.generation.saturating_add(1);
    }
}

#[derive(Debug, Clone)]
pub struct SpoolStore {
    root: PathBuf,
    policy: SpoolPolicy,
}

impl SpoolStore {
    pub fn new(root: impl Into<PathBuf>, policy: SpoolPolicy) -> Self {
        Self {
            root: root.into(),
            policy,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn enqueue(
        &self,
        submission: &Submission,
        now: DateTime<Utc>,
    ) -> Result<SubmissionId, SpoolError> {
        fs::create_dir_all(&self.root).map_err(|source| self.io(&self.root, source))?;
        let bytes = submission.to_json_bytes(now)?;
        let request_body = String::from_utf8(bytes).expect("serde_json always emits UTF-8");
        let state = self.recover(now)?;
        if let Some(existing) = self.load(submission.submission_id, now)? {
            return if existing.request_body == request_body {
                Ok(submission.submission_id)
            } else {
                Err(SpoolError::IdCollision)
            };
        }
        if state.entries.len() + state.corrupt.len() >= self.policy.max_items {
            return Err(SpoolError::ItemLimit(self.policy.max_items));
        }
        let item = StoredQueueItem {
            record_version: SPOOL_RECORD_VERSION,
            generation: 0,
            submission_id: submission.submission_id,
            route_class: submission.route_class,
            request_body,
            enqueued_at: now,
            expires_at: now + self.policy.max_age,
            attempts: 0,
            next_attempt_at: now,
            status: QueueEntryStatus::Pending,
        };
        let encoded_len = serde_json::to_vec(&item)
            .map_err(SpoolError::Serialize)?
            .len() as u64;
        if self.directory_usage()?.saturating_add(encoded_len) > self.policy.max_disk_bytes {
            return Err(SpoolError::ByteLimit(self.policy.max_disk_bytes));
        }
        self.persist(&item)?;
        Ok(submission.submission_id)
    }

    pub fn recover(&self, now: DateTime<Utc>) -> Result<QueueState, SpoolError> {
        fs::create_dir_all(&self.root).map_err(|source| self.io(&self.root, source))?;
        let mut candidates: BTreeMap<SubmissionId, (StoredQueueItem, Submission)> = BTreeMap::new();
        let mut corrupt = Vec::new();
        for path in self.json_paths()? {
            match self.read_record(&path, now) {
                Ok((item, submission)) => {
                    let replace = candidates
                        .get(&item.submission_id)
                        .is_none_or(|(current, _)| item.generation > current.generation);
                    if replace {
                        candidates.insert(item.submission_id, (item, submission));
                    }
                }
                Err(reason) => corrupt.push(CorruptEntry {
                    file_name: path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("<non-utf8>")
                        .to_string(),
                    reason,
                }),
            }
        }

        let mut entries = Vec::new();
        let mut expired = Vec::new();
        for (id, (item, submission)) in candidates {
            if item.expires_at <= now {
                self.delete(id)?;
                expired.push(id);
                continue;
            }
            entries.push(QueueEntry {
                submission_id: id,
                kind: submission.kind,
                status: item.status,
                attempts: item.attempts,
                enqueued_at: item.enqueued_at,
                expires_at: item.expires_at,
                next_attempt_at: item.next_attempt_at,
                request_bytes: item.request_body.len(),
            });
        }
        entries.sort_by_key(|entry| (entry.next_attempt_at, entry.submission_id));
        corrupt.sort_by(|left, right| left.file_name.cmp(&right.file_name));
        expired.sort();
        Ok(QueueState {
            entries,
            corrupt,
            expired,
        })
    }

    /// The queued request, so a caller can give a refused report's text back.
    pub fn submission(
        &self,
        id: SubmissionId,
        now: DateTime<Utc>,
    ) -> Result<Option<Submission>, SpoolError> {
        let item = self.load(id, now)?;
        Ok(item.and_then(|item| Submission::from_json(item.request_body.as_bytes(), now).ok()))
    }

    pub fn delete(&self, id: SubmissionId) -> Result<bool, SpoolError> {
        let mut removed = false;
        if !self.root.exists() {
            return Ok(false);
        }
        for path in self.json_paths()? {
            if file_identity(&path).is_some_and(|(candidate, _)| candidate == id) {
                fs::remove_file(&path).map_err(|source| self.io(&path, source))?;
                removed = true;
            }
        }
        Ok(removed)
    }

    pub fn delete_corrupt(&self, file_name: &str) -> Result<bool, SpoolError> {
        let path = Path::new(file_name);
        if path.file_name().and_then(|name| name.to_str()) != Some(file_name)
            || !file_name.ends_with(".json")
        {
            return Err(SpoolError::UnsafeFileName);
        }
        let target = self.root.join(file_name);
        match fs::remove_file(&target) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(self.io(&target, source)),
        }
    }

    pub(crate) fn load(
        &self,
        id: SubmissionId,
        now: DateTime<Utc>,
    ) -> Result<Option<StoredQueueItem>, SpoolError> {
        let mut newest: Option<StoredQueueItem> = None;
        if !self.root.exists() {
            return Ok(None);
        }
        for path in self.json_paths()? {
            if file_identity(&path).is_none_or(|(candidate, _)| candidate != id) {
                continue;
            }
            if let Ok((item, _)) = self.read_record(&path, now) {
                if newest
                    .as_ref()
                    .is_none_or(|current| item.generation > current.generation)
                {
                    newest = Some(item);
                }
            }
        }
        Ok(newest)
    }

    pub(crate) fn update(&self, item: &StoredQueueItem) -> Result<(), SpoolError> {
        self.persist(item)
    }

    fn persist(&self, item: &StoredQueueItem) -> Result<(), SpoolError> {
        fs::create_dir_all(&self.root).map_err(|source| self.io(&self.root, source))?;
        let bytes = serde_json::to_vec(item).map_err(SpoolError::Serialize)?;
        let final_path = self
            .root
            .join(record_file_name(item.submission_id, item.generation));
        let temporary = self.root.join(format!(
            ".{}.{}.{}.tmp",
            item.submission_id,
            item.generation,
            uuid::Uuid::new_v4()
        ));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|source| self.io(&temporary, source))?;
        if let Err(source) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            let _ = fs::remove_file(&temporary);
            return Err(self.io(&temporary, source));
        }
        drop(file);
        if let Err(source) = fs::rename(&temporary, &final_path) {
            let _ = fs::remove_file(&temporary);
            return Err(self.io(&final_path, source));
        }
        for path in self.json_paths()? {
            if let Some((id, generation)) = file_identity(&path) {
                if id == item.submission_id && generation < item.generation {
                    fs::remove_file(&path).map_err(|source| self.io(&path, source))?;
                }
            }
        }
        Ok(())
    }

    fn read_record(
        &self,
        path: &Path,
        now: DateTime<Utc>,
    ) -> Result<(StoredQueueItem, Submission), String> {
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        let item: StoredQueueItem =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if item.record_version != SPOOL_RECORD_VERSION {
            return Err("unsupported spool record version".to_string());
        }
        if file_identity(path) != Some((item.submission_id, item.generation)) {
            return Err("record identity does not match its file name".to_string());
        }
        let submission = Submission::from_json(item.request_body.as_bytes(), now)
            .map_err(|error| error.to_string())?;
        if submission.submission_id != item.submission_id
            || submission.route_class != item.route_class
        {
            return Err("record metadata does not match its request body".to_string());
        }
        Ok((item, submission))
    }

    fn json_paths(&self) -> Result<Vec<PathBuf>, SpoolError> {
        let mut paths = Vec::new();
        let entries = fs::read_dir(&self.root).map_err(|source| self.io(&self.root, source))?;
        for entry in entries {
            let entry = entry.map_err(|source| self.io(&self.root, source))?;
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) == Some("json") {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    fn directory_usage(&self) -> Result<u64, SpoolError> {
        self.json_paths()?
            .into_iter()
            .try_fold(0_u64, |total, path| {
                let size = fs::metadata(&path)
                    .map_err(|source| self.io(&path, source))?
                    .len();
                Ok(total.saturating_add(size))
            })
    }

    fn io(&self, path: &Path, source: std::io::Error) -> SpoolError {
        SpoolError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

fn record_file_name(id: SubmissionId, generation: u64) -> String {
    format!("{id}.{generation:020}.json")
}

fn file_identity(path: &Path) -> Option<(SubmissionId, u64)> {
    let name = path.file_name()?.to_str()?.strip_suffix(".json")?;
    let (id, generation) = name.rsplit_once('.')?;
    Some((SubmissionId::parse(id).ok()?, generation.parse().ok()?))
}
