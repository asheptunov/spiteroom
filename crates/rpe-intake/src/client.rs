use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Duration, Utc};

use crate::contract::{
    canonical_request_sha256, Receipt, Submission, SubmissionId, SubmissionKind, ValidationCode,
    ValidationError,
};
use crate::spool::{QueueEntryStatus, QueueState, SpoolError, SpoolStore};
use crate::transport::{RetryClass, RetryClassifier, SubmissionTransport, TransportError};

pub trait Clock {
    fn now(&self) -> DateTime<Utc>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

pub trait JitterSource {
    fn next_u64(&mut self) -> u64;
}

#[derive(Debug, Clone)]
pub struct XorShiftJitter {
    state: u64,
}

impl XorShiftJitter {
    pub fn seeded(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9e37_79b9_7f4a_7c15
            } else {
                seed
            },
        }
    }

    pub fn from_system() -> Self {
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let uuid = uuid::Uuid::new_v4().as_u128() as u64;
        Self::seeded(time ^ uuid)
    }
}

impl JitterSource for XorShiftJitter {
    fn next_u64(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    pub initial: StdDuration,
    pub maximum: StdDuration,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            initial: StdDuration::from_secs(5),
            maximum: StdDuration::from_secs(6 * 60 * 60),
        }
    }
}

impl BackoffPolicy {
    pub fn delay(self, attempts: u32, random: u64) -> StdDuration {
        let shift = attempts.saturating_sub(1).min(31);
        let base_ms = self.initial.as_millis().min(u64::MAX as u128) as u64;
        let maximum_ms = self.maximum.as_millis().min(u64::MAX as u128) as u64;
        let exponential = base_ms.saturating_mul(1_u64 << shift).min(maximum_ms);
        let lower = exponential.saturating_mul(3) / 4;
        let width = exponential / 2;
        StdDuration::from_millis(lower.saturating_add(random % width.saturating_add(1)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Delivered(Receipt),
    RetryScheduled {
        submission_id: SubmissionId,
        attempts: u32,
        next_attempt_at: DateTime<Utc>,
        error: TransportError,
    },
    PermanentlyFailed {
        submission_id: SubmissionId,
        error: TransportError,
    },
    Expired(SubmissionId),
    NotDue(SubmissionId),
}

pub struct SubmissionClient<T, C, J> {
    spool: SpoolStore,
    transport: T,
    clock: C,
    jitter: J,
    classifier: RetryClassifier,
    backoff: BackoffPolicy,
}

impl<T, C, J> SubmissionClient<T, C, J>
where
    T: SubmissionTransport,
    C: Clock,
    J: JitterSource,
{
    pub fn new(
        spool: SpoolStore,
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
            classifier: RetryClassifier,
            backoff,
        }
    }

    pub fn enqueue(&self, submission: &Submission) -> Result<SubmissionId, SpoolError> {
        if submission.kind == SubmissionKind::TelemetryBatch {
            return Err(SpoolError::InvalidSubmission(ValidationError::new(
                ValidationCode::TelemetryNotEnabled,
                "$.kind",
                "telemetry_batch is schema-reserved and has no MVP route",
            )));
        }
        self.spool.enqueue(submission, self.clock.now())
    }

    pub fn queue_state(&self) -> Result<QueueState, SpoolError> {
        self.spool.recover(self.clock.now())
    }

    pub fn retry_now(&self, id: SubmissionId) -> Result<(), SpoolError> {
        let now = self.clock.now();
        let mut item = self.spool.load(id, now)?.ok_or(SpoolError::NotFound(id))?;
        item.set_retry(0, now, QueueEntryStatus::Pending);
        self.spool.update(&item)
    }

    pub fn delete(&self, id: SubmissionId) -> Result<bool, SpoolError> {
        self.spool.delete(id)
    }

    pub fn process_due(&mut self) -> Result<Vec<DeliveryOutcome>, SpoolError> {
        let now = self.clock.now();
        let state = self.spool.recover(now)?;
        let mut outcomes = state
            .expired
            .into_iter()
            .map(DeliveryOutcome::Expired)
            .collect::<Vec<_>>();
        for entry in state.entries {
            if entry.status != QueueEntryStatus::Pending || entry.next_attempt_at > now {
                continue;
            }
            outcomes.push(self.attempt(entry.submission_id)?);
        }
        Ok(outcomes)
    }

    pub fn attempt(&mut self, id: SubmissionId) -> Result<DeliveryOutcome, SpoolError> {
        let now = self.clock.now();
        let mut item = self.spool.load(id, now)?.ok_or(SpoolError::NotFound(id))?;
        if item.expires_at <= now {
            self.spool.delete(id)?;
            return Ok(DeliveryOutcome::Expired(id));
        }
        if item.next_attempt_at > now {
            return Ok(DeliveryOutcome::NotDue(id));
        }
        match self
            .transport
            .submit(item.route_class, item.request_body.as_bytes())
            .and_then(|receipt| verify_receipt(receipt, id, item.request_body.as_bytes()))
        {
            Ok(receipt) => {
                self.spool.delete(id)?;
                Ok(DeliveryOutcome::Delivered(receipt))
            }
            Err(error) if self.classifier.classify(&error) == RetryClass::Retryable => {
                let attempts = item.attempts.saturating_add(1);
                let delay = self.backoff.delay(attempts, self.jitter.next_u64());
                let chrono_delay = Duration::from_std(delay).unwrap_or(Duration::MAX);
                let next_attempt_at = now
                    .checked_add_signed(chrono_delay)
                    .unwrap_or(DateTime::<Utc>::MAX_UTC);
                item.set_retry(attempts, next_attempt_at, QueueEntryStatus::Pending);
                self.spool.update(&item)?;
                Ok(DeliveryOutcome::RetryScheduled {
                    submission_id: id,
                    attempts,
                    next_attempt_at,
                    error,
                })
            }
            Err(error) => {
                item.set_retry(
                    item.attempts.saturating_add(1),
                    now,
                    QueueEntryStatus::PermanentlyFailed {
                        reason: error.to_string(),
                    },
                );
                self.spool.update(&item)?;
                Ok(DeliveryOutcome::PermanentlyFailed {
                    submission_id: id,
                    error,
                })
            }
        }
    }
}

fn verify_receipt(
    receipt: Receipt,
    expected_id: SubmissionId,
    request_body: &[u8],
) -> Result<Receipt, TransportError> {
    if receipt.submission_id != expected_id {
        return Err(TransportError::InvalidResponse(
            "receipt submission ID does not match the queued request".to_string(),
        ));
    }
    let digest = canonical_request_sha256(request_body)
        .map_err(|error| TransportError::InvalidResponse(error.to_string()))?;
    if receipt.canonical_request_sha256 != digest {
        return Err(TransportError::InvalidResponse(
            "receipt digest does not match the queued request".to_string(),
        ));
    }
    Ok(receipt)
}
