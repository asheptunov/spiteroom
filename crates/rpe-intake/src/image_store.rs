//! Reports with images that are waiting to be sent: one directory each, holding
//! the request and the image files.
//!
//! A report appears by renaming a finished directory, changes by replacing its
//! record, and leaves by renaming the directory away before it is removed, so a
//! crash never leaves half a report. Leftovers are cleared on the next look.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::contract::SubmissionId;
use crate::contract_v2::{ImageAttachment, MAX_IMAGE_BYTES};
use crate::image_prep::PreparedImage;
use crate::spool::{CorruptEntry, QueueEntryStatus, SpoolError, SpoolPolicy};

const RECORD_VERSION: u8 = 1;
const RECORD: &str = "report.json";
const NEW: &str = ".new-";
const TRASH: &str = ".trash-";
/// A directory still being written may belong to another copy of the app.
const ABANDONED_AFTER: StdDuration = StdDuration::from_secs(60 * 60);

/// The server has the text. Images may still be added until `upload_until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Accepted {
    pub receipt_id: String,
    pub upload_until: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImageRecord {
    record_version: u8,
    pub submission_id: SubmissionId,
    /// The v1 request that goes instead if images are not wanted.
    pub text_request: String,
    pub image_request: String,
    pub enqueued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub attempts: u32,
    pub server_failures: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub status: QueueEntryStatus,
    pub text_only: bool,
    pub accepted: Option<Accepted>,
    pub sent: BTreeSet<String>,
    pub dropped: BTreeSet<String>,
}

impl ImageRecord {
    pub fn new(
        submission_id: SubmissionId,
        text_request: String,
        image_request: String,
        now: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Self {
        Self {
            record_version: RECORD_VERSION,
            submission_id,
            text_request,
            image_request,
            enqueued_at: now,
            expires_at,
            attempts: 0,
            server_failures: 0,
            next_attempt_at: now,
            status: QueueEntryStatus::Pending,
            text_only: false,
            accepted: None,
            sent: BTreeSet::new(),
            dropped: BTreeSet::new(),
        }
    }

    pub fn attachments(&self) -> Vec<ImageAttachment> {
        #[derive(Deserialize)]
        struct Declared {
            attachments: Vec<ImageAttachment>,
        }
        serde_json::from_str::<Declared>(&self.image_request)
            .map(|declared| declared.attachments)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub struct ImageSpool {
    root: PathBuf,
    policy: SpoolPolicy,
}

impl ImageSpool {
    /// `root` must be a directory of its own, apart from the text report
    /// spools: `<data>/intake/feedback-images`.
    pub fn new(root: impl Into<PathBuf>, policy: SpoolPolicy) -> Self {
        Self {
            root: root.into(),
            policy,
        }
    }

    pub(crate) fn max_age(&self) -> chrono::Duration {
        self.policy.max_age
    }

    pub(crate) fn create(
        &self,
        record: &ImageRecord,
        images: &[PreparedImage],
        now: DateTime<Utc>,
    ) -> Result<(), SpoolError> {
        let (records, corrupt) = self.scan(now)?;
        if let Some(existing) = records
            .iter()
            .find(|existing| existing.submission_id == record.submission_id)
        {
            let pictures = |record: &ImageRecord| {
                let attachments = record.attachments().into_iter();
                attachments.map(|a| (a.sha256, a.role)).collect::<Vec<_>>()
            };
            return if existing.text_request == record.text_request
                && pictures(existing) == pictures(record)
            {
                Ok(())
            } else {
                Err(SpoolError::IdCollision)
            };
        }
        if records.len() + corrupt.len() >= self.policy.max_items {
            return Err(SpoolError::ItemLimit(self.policy.max_items));
        }
        let json = serde_json::to_vec(record).map_err(SpoolError::Serialize)?;
        let size = images
            .iter()
            .map(|image| image.bytes.len() as u64)
            .sum::<u64>()
            + json.len() as u64;
        if self.usage()?.saturating_add(size) > self.policy.max_disk_bytes {
            return Err(SpoolError::ByteLimit(self.policy.max_disk_bytes));
        }
        let building = self.root.join(format!("{NEW}{}", Uuid::new_v4()));
        let written = (|| {
            fs::create_dir(&building).map_err(|source| io(&building, source))?;
            for (attachment, image) in record.attachments().iter().zip(images) {
                write_file(&building.join(&attachment.attachment_id), &image.bytes)?;
            }
            write_file(&building.join(RECORD), &json)?;
            let target = self.directory(record.submission_id);
            fs::rename(&building, &target).map_err(|source| io(&target, source))
        })();
        if written.is_err() {
            let _ = fs::remove_dir_all(&building);
        }
        written
    }

    pub(crate) fn load(&self, id: SubmissionId) -> Option<ImageRecord> {
        read_record(&self.directory(id), id).ok()
    }

    pub(crate) fn save(&self, record: &ImageRecord) -> Result<(), SpoolError> {
        let directory = self.directory(record.submission_id);
        let json = serde_json::to_vec(record).map_err(SpoolError::Serialize)?;
        let temporary = directory.join(format!(".{}.tmp", Uuid::new_v4()));
        let target = directory.join(RECORD);
        write_file(&temporary, &json)?;
        fs::rename(&temporary, &target).map_err(|source| {
            let _ = fs::remove_file(&temporary);
            io(&target, source)
        })
    }

    /// The bytes of one image, only if they are still what was declared.
    pub(crate) fn image(&self, id: SubmissionId, attachment: &ImageAttachment) -> Option<Vec<u8>> {
        // The name comes from a file on disk, so it must not be a path.
        let name = attachment.attachment_id.strip_prefix("att_")?;
        if !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        let path = self.directory(id).join(&attachment.attachment_id);
        if fs::metadata(&path).ok()?.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        (bytes.len() as u64 == attachment.byte_length
            && crate::contract_v2::sha256_hex(&bytes) == attachment.sha256)
            .then_some(bytes)
    }

    pub fn delete(&self, id: SubmissionId) -> Result<bool, SpoolError> {
        self.remove(&self.directory(id))
    }

    /// Removes one of the entries that [`Self::scan`] could not read.
    pub fn delete_corrupt(&self, name: &str) -> Result<bool, SpoolError> {
        if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
            return Err(SpoolError::UnsafeFileName);
        }
        self.remove(&self.root.join(name))
    }

    /// Every readable report, and the entries that are not. Clears leftovers,
    /// and unreadable entries older than a report may get.
    pub(crate) fn scan(
        &self,
        now: DateTime<Utc>,
    ) -> Result<(Vec<ImageRecord>, Vec<CorruptEntry>), SpoolError> {
        fs::create_dir_all(&self.root).map_err(|source| io(&self.root, source))?;
        let max_age = self.policy.max_age.to_std().unwrap_or(StdDuration::MAX);
        let mut records = Vec::new();
        let mut corrupt = Vec::new();
        for path in self.entries()? {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string();
            if name.starts_with(TRASH) {
                let _ = fs::remove_dir_all(&path);
            } else if name.starts_with(NEW) {
                if older_than(&path, now, ABANDONED_AFTER) {
                    let _ = fs::remove_dir_all(&path);
                }
            } else if name.starts_with('.') {
                // The system's own files, such as macOS's .DS_Store.
            } else {
                let read = SubmissionId::parse(&name)
                    .map_err(|_| "not a saved report".to_string())
                    .and_then(|id| read_record(&path, id));
                match read {
                    Ok(record) => records.push(record),
                    Err(_) if older_than(&path, now, max_age) => {
                        self.remove(&path)?;
                    }
                    Err(reason) => corrupt.push(CorruptEntry {
                        file_name: name,
                        reason,
                    }),
                }
            }
        }
        records.sort_by_key(|record| (record.next_attempt_at, record.submission_id));
        Ok((records, corrupt))
    }

    fn directory(&self, id: SubmissionId) -> PathBuf {
        self.root.join(id.to_string())
    }

    fn remove(&self, path: &Path) -> Result<bool, SpoolError> {
        if !path.exists() {
            return Ok(false);
        }
        if !path.is_dir() {
            fs::remove_file(path).map_err(|source| io(path, source))?;
            return Ok(true);
        }
        let trash = self.root.join(format!("{TRASH}{}", Uuid::new_v4()));
        match fs::rename(path, &trash) {
            // Gone as a report already. A failure here is retried by `scan`.
            Ok(()) => {
                let _ = fs::remove_dir_all(&trash);
                Ok(true)
            }
            Err(_) => {
                fs::remove_dir_all(path).map_err(|source| io(path, source))?;
                Ok(true)
            }
        }
    }

    fn entries(&self) -> Result<Vec<PathBuf>, SpoolError> {
        fs::read_dir(&self.root)
            .map_err(|source| io(&self.root, source))?
            .map(|entry| {
                entry
                    .map(|entry| entry.path())
                    .map_err(|source| io(&self.root, source))
            })
            .collect()
    }

    fn usage(&self) -> Result<u64, SpoolError> {
        let mut total = 0_u64;
        for path in self.entries()? {
            for file in fs::read_dir(&path).into_iter().flatten().flatten() {
                total = total.saturating_add(file.metadata().map_or(0, |data| data.len()));
            }
        }
        Ok(total)
    }
}

fn read_record(directory: &Path, id: SubmissionId) -> Result<ImageRecord, String> {
    let bytes = fs::read(directory.join(RECORD)).map_err(|error| error.to_string())?;
    let record: ImageRecord = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if record.record_version != RECORD_VERSION || record.submission_id != id {
        return Err("unsupported or misplaced report record".to_string());
    }
    Ok(record)
}

fn older_than(path: &Path, now: DateTime<Utc>, age: StdDuration) -> bool {
    fs::metadata(path)
        .and_then(|data| data.modified())
        .is_ok_and(|modified| {
            SystemTime::from(now)
                .duration_since(modified)
                .is_ok_and(|passed| passed > age)
        })
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), SpoolError> {
    let mut file = File::create_new(path).map_err(|source| io(path, source))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|source| io(path, source))
}

fn io(path: &Path, source: std::io::Error) -> SpoolError {
    SpoolError::Io {
        path: path.to_path_buf(),
        source,
    }
}
