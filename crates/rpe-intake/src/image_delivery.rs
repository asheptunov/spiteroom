//! One attempt at one saved report. Progress is written after every step, so a
//! restart continues where this stopped.

use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};

use crate::client::{Clock, JitterSource};
use crate::contract::{canonical_request_sha256, Receipt, RouteClass, SubmissionId};
use crate::contract_v2::ImageReceipt;
use crate::image_client::{ImageFeedbackClient, ImageOutcome};
use crate::image_store::{Accepted, ImageRecord};
use crate::spool::{QueueEntryStatus, SpoolError};
use crate::transport::{RetryClass, RetryClassifier, TransportError};
use crate::transport_v2::{ImageRequestError, ImageTransport};

/// The server keeps a report open for images for an hour.
const UPLOAD_WINDOW: Duration = Duration::hours(1);
/// After this many server errors, hours apart at the end, send the text alone.
const SERVER_FAILURES_BEFORE_TEXT_ONLY: u32 = 12;
const LONGEST_RETRY_AFTER: StdDuration = StdDuration::from_secs(24 * 60 * 60);

impl<T, C, J> ImageFeedbackClient<T, C, J>
where
    T: ImageTransport,
    C: Clock,
    J: JitterSource,
{
    pub fn attempt(&mut self, id: SubmissionId) -> Result<ImageOutcome, SpoolError> {
        let now = self.clock.now();
        let record = self.spool.load(id).ok_or(SpoolError::NotFound(id))?;
        let window_closed = record
            .accepted
            .as_ref()
            .is_some_and(|accepted| accepted.upload_until <= now);
        if record.expires_at <= now || window_closed {
            return self.give_up(&record);
        }
        if let QueueEntryStatus::PermanentlyFailed { reason } = &record.status {
            return Ok(ImageOutcome::Refused {
                submission_id: id,
                reason: reason.clone(),
            });
        }
        if record.next_attempt_at > now {
            return Ok(ImageOutcome::NotDue(id));
        }
        if record.text_only {
            self.send_text(record)
        } else {
            self.send_with_images(record)
        }
    }

    fn send_with_images(&mut self, mut record: ImageRecord) -> Result<ImageOutcome, SpoolError> {
        let id = record.submission_id;
        let attachments = record.attachments();
        let waiting: Vec<_> = attachments
            .into_iter()
            .filter(|a| !record.sent.contains(&a.attachment_id))
            .filter(|a| !record.dropped.contains(&a.attachment_id))
            .collect();
        if record.accepted.is_some() && waiting.is_empty() {
            return self.delivered(&record);
        }
        let token = match self.tokens.get(&id) {
            Some(token) => token.clone(),
            None => {
                let body = record.image_request.as_bytes();
                let answer = self
                    .transport
                    .submit_images(body)
                    .and_then(|receipt| verify(receipt, id, body));
                let receipt = match answer {
                    Ok(receipt) => receipt,
                    Err(failure) => return self.submit_failed(record, failure),
                };
                if record.accepted.is_none() {
                    // Counted on this computer's clock, which may not be the server's.
                    let window =
                        receipt.upload.expires_at.as_datetime() - receipt.received_at.as_datetime();
                    record.accepted = Some(Accepted {
                        receipt_id: receipt.receipt_id,
                        upload_until: self.clock.now() + window.min(UPLOAD_WINDOW),
                    });
                    record.attempts = 0;
                    self.spool.save(&record)?;
                }
                self.tokens.insert(id, receipt.upload.token.clone());
                receipt.upload.token
            }
        };
        for attachment in waiting {
            let Some(bytes) = self.spool.image(id, &attachment) else {
                record.dropped.insert(attachment.attachment_id);
                self.spool.save(&record)?;
                continue;
            };
            match self.transport.upload_image(
                id,
                &attachment.attachment_id,
                &token,
                attachment.media_type,
                &bytes,
            ) {
                Ok(()) => {
                    record.sent.insert(attachment.attachment_id);
                }
                Err(failure) if failure.retryable => return self.defer(record, failure),
                // The report takes no more images: closed, deleted or switched off.
                Err(failure) if failure.status() == Some(404) => break,
                Err(_) => {
                    record.dropped.insert(attachment.attachment_id);
                }
            }
            self.spool.save(&record)?;
        }
        self.delivered(&record)
    }

    fn submit_failed(
        &mut self,
        mut record: ImageRecord,
        failure: ImageRequestError,
    ) -> Result<ImageOutcome, SpoolError> {
        if *failure.error == TransportError::InsecureEndpoint {
            return self.refuse(record, failure.error.to_string());
        }
        if matches!(
            *failure.error,
            TransportError::InvalidResponse(_) | TransportError::Http { status: 500.., .. }
        ) {
            record.server_failures = record.server_failures.saturating_add(1);
        }
        let give_up_on_images =
            !failure.retryable || record.server_failures >= SERVER_FAILURES_BEFORE_TEXT_ONLY;
        if record.accepted.is_some() {
            return if failure.retryable {
                self.defer(record, failure)
            } else {
                self.delivered(&record)
            };
        }
        // The ID is this report's own, so a conflict means the server has it.
        if failure.status() == Some(409) {
            return self.delivered(&record);
        }
        if give_up_on_images {
            // Saved first: once the text has gone, images must not follow.
            record.text_only = true;
            record.attempts = 0;
            self.spool.save(&record)?;
            return self.send_text(record);
        }
        self.defer(record, failure)
    }

    /// The same submission ID on v1. If the server already has it with images,
    /// it answers 409 and keeps one copy.
    fn send_text(&mut self, record: ImageRecord) -> Result<ImageOutcome, SpoolError> {
        let id = record.submission_id;
        let body = record.text_request.as_bytes();
        let answer = self
            .transport
            .submit(RouteClass::General, body)
            .and_then(|receipt| verify_text(receipt, id, body));
        match answer {
            Ok(receipt) => {
                self.delete(id)?;
                Ok(ImageOutcome::Delivered {
                    submission_id: id,
                    receipt_id: Some(receipt.receipt_id),
                    images_sent: 0,
                    images_total: record.attachments().len(),
                })
            }
            Err(TransportError::Http { status: 409, .. }) => self.delivered(&record),
            Err(error) if RetryClassifier.classify(&error) == RetryClass::Retryable => self.defer(
                record,
                ImageRequestError {
                    error: Box::new(error),
                    retryable: true,
                    retry_after: None,
                },
            ),
            Err(error) => self.refuse(record, error.to_string()),
        }
    }

    fn defer(
        &mut self,
        mut record: ImageRecord,
        failure: ImageRequestError,
    ) -> Result<ImageOutcome, SpoolError> {
        record.attempts = record.attempts.saturating_add(1);
        let delay = self
            .backoff
            .delay(record.attempts, self.jitter.next_u64())
            .max(failure.retry_after.unwrap_or_default())
            .min(LONGEST_RETRY_AFTER);
        let next: DateTime<Utc> =
            self.clock.now() + Duration::from_std(delay).unwrap_or(UPLOAD_WINDOW);
        // No point in waiting past the time images are accepted.
        if record
            .accepted
            .as_ref()
            .is_some_and(|accepted| next >= accepted.upload_until)
        {
            return self.delivered(&record);
        }
        record.next_attempt_at = next;
        self.spool.save(&record)?;
        Ok(ImageOutcome::Waiting {
            submission_id: record.submission_id,
            next_attempt_at: next,
            text_delivered: record.accepted.is_some(),
            images_sent: record.sent.len(),
            images_total: record.attachments().len(),
            error: *failure.error,
        })
    }

    fn refuse(
        &mut self,
        mut record: ImageRecord,
        reason: String,
    ) -> Result<ImageOutcome, SpoolError> {
        record.status = QueueEntryStatus::PermanentlyFailed {
            reason: reason.clone(),
        };
        self.spool.save(&record)?;
        Ok(ImageOutcome::Refused {
            submission_id: record.submission_id,
            reason,
        })
    }
}

fn verify(
    receipt: ImageReceipt,
    id: SubmissionId,
    body: &[u8],
) -> Result<ImageReceipt, ImageRequestError> {
    let matches = receipt.submission_id == id
        && canonical_request_sha256(body)
            .is_ok_and(|digest| digest == receipt.canonical_request_sha256);
    if matches {
        Ok(receipt)
    } else {
        Err(ImageRequestError {
            error: Box::new(TransportError::InvalidResponse(
                "receipt does not match the queued request".into(),
            )),
            retryable: true,
            retry_after: None,
        })
    }
}

fn verify_text(receipt: Receipt, id: SubmissionId, body: &[u8]) -> Result<Receipt, TransportError> {
    let matches = receipt.submission_id == id
        && canonical_request_sha256(body)
            .is_ok_and(|digest| digest == receipt.canonical_request_sha256);
    matches.then_some(receipt).ok_or_else(|| {
        TransportError::InvalidResponse("receipt does not match the queued request".into())
    })
}
