//! Queues reports with images and delivers them: the report first, then each
//! image. The text is delivered even when the images can't be.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::client::{BackoffPolicy, Clock, JitterSource};
use crate::contract::{Submission, SubmissionId};
use crate::contract_v2::{ImageSubmission, UploadToken};
use crate::image_prep::{ColorHandling, PreparedImage};
use crate::image_store::{ImageRecord, ImageSpool};
use crate::spool::{CorruptEntry, QueueEntryStatus, SpoolError};
use crate::transport::TransportError;
use crate::transport_v2::ImageTransport;

/// Where one report with images stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageOutcome {
    /// The server has the text, and no more will be sent. All images arrived
    /// if `images_sent == images_total`. There is no receipt ID when the server
    /// had the report already but its answer never arrived.
    Delivered {
        submission_id: SubmissionId,
        receipt_id: Option<String>,
        images_sent: usize,
        images_total: usize,
    },
    /// To be tried again. With `text_delivered`, only images are outstanding.
    Waiting {
        submission_id: SubmissionId,
        next_attempt_at: DateTime<Utc>,
        text_delivered: bool,
        images_sent: usize,
        images_total: usize,
        error: TransportError,
    },
    /// The server will not take the report. It stays saved, so the text and
    /// images can be given back, until it is deleted.
    Refused {
        submission_id: SubmissionId,
        reason: String,
    },
    /// Too old to send, and never delivered. It has been deleted.
    Expired(SubmissionId),
    NotDue(SubmissionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEntry {
    pub submission_id: SubmissionId,
    pub status: QueueEntryStatus,
    pub next_attempt_at: DateTime<Utc>,
    pub text_delivered: bool,
    pub images_sent: usize,
    pub images_total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageQueueState {
    pub entries: Vec<ImageEntry>,
    pub corrupt: Vec<CorruptEntry>,
    /// Reports that were too old and have just been deleted.
    pub finished: Vec<ImageOutcome>,
}

/// Blocks on the network, so it belongs on a worker thread.
pub struct ImageFeedbackClient<T, C, J> {
    pub(crate) spool: ImageSpool,
    pub(crate) transport: T,
    pub(crate) clock: C,
    pub(crate) jitter: J,
    pub(crate) backoff: BackoffPolicy,
    pub(crate) tokens: HashMap<SubmissionId, UploadToken>,
}

impl<T, C, J> ImageFeedbackClient<T, C, J>
where
    T: ImageTransport,
    C: Clock,
    J: JitterSource,
{
    pub fn new(
        spool: ImageSpool,
        transport: T,
        clock: C,
        jitter: J,
        backoff: BackoffPolicy,
    ) -> Self {
        Self {
            spool,
            transport,
            clock,
            jitter,
            backoff,
            tokens: HashMap::new(),
        }
    }

    /// Saves a report and its images. `text` is an ordinary v1 feedback report
    /// without attachments. Without images, use `SubmissionClient` instead.
    pub fn enqueue(
        &self,
        text: &Submission,
        images: &[PreparedImage],
    ) -> Result<SubmissionId, SpoolError> {
        let now = self.clock.now();
        let with_images = ImageSubmission::new(text, images, now)?;
        let record = ImageRecord::new(
            text.submission_id,
            String::from_utf8_lossy(&text.to_json_bytes(now)?).into_owned(),
            String::from_utf8_lossy(&with_images.to_json_bytes()?).into_owned(),
            now,
            now + self.spool.max_age(),
        );
        self.spool.create(&record, images, now)?;
        Ok(text.submission_id)
    }

    /// What is saved, after deleting what is too old.
    pub fn queue_state(&mut self) -> Result<ImageQueueState, SpoolError> {
        let now = self.clock.now();
        let (records, corrupt) = self.spool.scan(now)?;
        let mut state = ImageQueueState {
            corrupt,
            ..ImageQueueState::default()
        };
        for record in records {
            if record.expires_at <= now {
                state.finished.push(self.give_up(&record)?);
                continue;
            }
            state.entries.push(ImageEntry {
                submission_id: record.submission_id,
                images_total: record.attachments().len(),
                images_sent: record.sent.len(),
                text_delivered: record.accepted.is_some(),
                next_attempt_at: record.next_attempt_at,
                status: record.status,
            });
        }
        Ok(state)
    }

    pub fn process_due(&mut self) -> Result<Vec<ImageOutcome>, SpoolError> {
        let state = self.queue_state()?;
        let now = self.clock.now();
        let mut outcomes = state.finished;
        for entry in state.entries {
            if entry.status == QueueEntryStatus::Pending && entry.next_attempt_at <= now {
                outcomes.push(self.attempt(entry.submission_id)?);
            }
        }
        Ok(outcomes)
    }

    pub fn retry_now(&self, id: SubmissionId) -> Result<(), SpoolError> {
        let mut record = self.spool.load(id).ok_or(SpoolError::NotFound(id))?;
        record.status = QueueEntryStatus::Pending;
        record.attempts = 0;
        record.next_attempt_at = self.clock.now();
        self.spool.save(&record)
    }

    pub fn delete(&mut self, id: SubmissionId) -> Result<bool, SpoolError> {
        self.tokens.remove(&id);
        self.spool.delete(id)
    }

    pub fn delete_corrupt(&self, name: &str) -> Result<bool, SpoolError> {
        self.spool.delete_corrupt(name)
    }

    /// The saved text report, to give a refused one back.
    pub fn submission(&self, id: SubmissionId) -> Option<Submission> {
        let record = self.spool.load(id)?;
        Submission::from_json(record.text_request.as_bytes(), self.clock.now()).ok()
    }

    /// The saved images that are still intact, to give a refused report back.
    /// Their `color` and size are not kept.
    pub fn images(&self, id: SubmissionId) -> Vec<PreparedImage> {
        let Some(record) = self.spool.load(id) else {
            return Vec::new();
        };
        record
            .attachments()
            .into_iter()
            .filter_map(|attachment| {
                let bytes = self.spool.image(id, &attachment)?;
                let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
                    .with_guessed_format()
                    .ok()?
                    .into_dimensions()
                    .ok()?;
                Some(PreparedImage {
                    width,
                    height,
                    media_type: attachment.media_type,
                    sha256: attachment.sha256,
                    role: attachment.role,
                    color: ColorHandling::AssumedSrgb,
                    bytes,
                })
            })
            .collect()
    }

    pub(crate) fn give_up(&mut self, record: &ImageRecord) -> Result<ImageOutcome, SpoolError> {
        if record.accepted.is_some() {
            return self.delivered(record);
        }
        self.delete(record.submission_id)?;
        Ok(ImageOutcome::Expired(record.submission_id))
    }

    pub(crate) fn delivered(&mut self, record: &ImageRecord) -> Result<ImageOutcome, SpoolError> {
        self.delete(record.submission_id)?;
        Ok(ImageOutcome::Delivered {
            submission_id: record.submission_id,
            receipt_id: record.accepted.as_ref().map(|a| a.receipt_id.clone()),
            images_sent: record.sent.len(),
            images_total: record.attachments().len(),
        })
    }
}
