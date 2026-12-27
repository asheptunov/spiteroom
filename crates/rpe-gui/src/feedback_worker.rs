//! Delivers the saved feedback reports in the background.
//!
//! The reports live in spools of their own, one for text and one for reports
//! with images. The crash report worker drains `intake/spool` and ignores
//! outcomes it doesn't know.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use egui::Context;
use rpe_intake::{
    BackoffPolicy, DeliveryOutcome, ImageFeedbackClient, ImageOutcome, ImageSpool, PreparedImage,
    QueueEntryStatus, SpoolPolicy, SpoolStore, Submission, SubmissionClient, SubmissionId,
    SystemClock, TransportError, UreqTransport, XorShiftJitter,
};

use super::images::Picture;
use super::report::Draft;

pub(super) const TEXT_TIMEOUT: Duration = Duration::from_secs(15);
const IMAGE_TIMEOUT: Duration = Duration::from_secs(60);

type ImageClient = ImageFeedbackClient<UreqTransport, SystemClock, XorShiftJitter>;

/// Tests talk to their own server on this computer and nothing else.
pub(super) fn guard(endpoint: &str) {
    assert!(
        !cfg!(test) || endpoint.starts_with("http://127.0.0.1:"),
        "a test tried to send feedback to {endpoint}"
    );
}

pub(super) fn transport(
    endpoint: String,
    timeout: Duration,
) -> Result<UreqTransport, TransportError> {
    guard(&endpoint);
    UreqTransport::new(endpoint, timeout)
}

pub(super) fn image_spool(data_dir: &Path) -> ImageSpool {
    ImageSpool::new(
        data_dir.join("intake").join("feedback-images"),
        SpoolPolicy::default(),
    )
}

fn image_client(data_dir: &Path, endpoint: String) -> Result<ImageClient, TransportError> {
    Ok(ImageFeedbackClient::new(
        image_spool(data_dir),
        transport(endpoint, IMAGE_TIMEOUT)?,
        SystemClock,
        XorShiftJitter::from_system(),
        BackoffPolicy::default(),
    ))
}

/// Writes a report to disk, with its images if it has any.
pub(super) fn save(
    data_dir: &Path,
    endpoint: &str,
    submission: &Submission,
    images: &[PreparedImage],
) -> Result<SubmissionId, String> {
    if images.is_empty() {
        return spool(data_dir)
            .enqueue(submission, chrono::Utc::now())
            .map_err(|error| error.to_string());
    }
    image_client(data_dir, endpoint.to_owned())
        .map_err(|error| error.to_string())?
        .enqueue(submission, images)
        .map_err(|error| error.to_string())
}

/// A refused report with images, to put back in the window.
pub(super) struct Returned {
    pub draft: Draft,
    pub pictures: Vec<Picture>,
}

pub(super) fn spool(data_dir: &Path) -> SpoolStore {
    SpoolStore::new(
        data_dir.join("intake").join("feedback"),
        SpoolPolicy::default(),
    )
}

pub(super) enum Event {
    /// The report, its receipt ID, and for one with images how many arrived of
    /// how many. There is no receipt ID if the server's answer was lost.
    Delivered(SubmissionId, Option<String>, Option<(usize, usize)>),
    /// Not delivered yet. It will be tried again. True when only images are
    /// still to go.
    Waiting(SubmissionId, bool),
    /// The server will never take it. The report stays saved until the text is
    /// back in the window.
    Refused(SubmissionId, String, Option<Box<Returned>>),
    Expired(SubmissionId),
    Trouble(String),
}

pub(super) struct Worker {
    wake: Sender<()>,
    events: Receiver<Event>,
}

impl Worker {
    pub(super) fn spawn(data_dir: PathBuf, endpoint: String, ctx: Context) -> Self {
        guard(&endpoint);
        let (wake, woken) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            let send = |event| {
                let _ = sender.send(event);
                ctx.request_repaint();
            };
            run(&data_dir, endpoint, &woken, &send);
        });
        Self { wake, events }
    }

    /// Send what has just been saved without waiting for the next round.
    pub(super) fn wake(&self) {
        let _ = self.wake.send(());
    }

    pub(super) fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn run(data_dir: &Path, endpoint: String, woken: &Receiver<()>, send: &dyn Fn(Event)) {
    let clients = transport(endpoint.clone(), TEXT_TIMEOUT)
        .and_then(|text| Ok((text, image_client(data_dir, endpoint)?)));
    let (transport, mut images) = match clients {
        Ok(clients) => clients,
        Err(error) => return send(Event::Trouble(error.to_string())),
    };
    let mut client = SubmissionClient::new(
        spool(data_dir),
        transport,
        SystemClock,
        XorShiftJitter::from_system(),
        BackoffPolicy::default(),
    );
    resume(&mut client, send);
    resume_images(&mut images, send);
    loop {
        match client.process_due() {
            Ok(outcomes) => outcomes.into_iter().filter_map(event).for_each(send),
            Err(error) => send(Event::Trouble(error.to_string())),
        }
        match images.process_due() {
            Ok(outcomes) => outcomes
                .into_iter()
                .filter_map(|outcome| image_event(&images, outcome))
                .for_each(send),
            Err(error) => send(Event::Trouble(error.to_string())),
        }
        if woken.recv_timeout(Duration::from_secs(2)) == Err(mpsc::RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

fn unreadable(count: usize) -> Option<Event> {
    let news = match count {
        0 => return None,
        1 => "a saved report couldn't be read.".into(),
        n => format!("{n} saved reports couldn't be read."),
    };
    Some(Event::Trouble(news))
}

/// A new start is a new chance, whatever the last backoff said.
fn resume(
    client: &mut SubmissionClient<UreqTransport, SystemClock, XorShiftJitter>,
    send: &dyn Fn(Event),
) {
    match client.queue_state() {
        Ok(state) => {
            unreadable(state.corrupt.len()).into_iter().for_each(send);
            state
                .expired
                .into_iter()
                .for_each(|id| send(Event::Expired(id)));
            for entry in state.entries {
                match entry.status {
                    QueueEntryStatus::Pending => {
                        if let Err(error) = client.retry_now(entry.submission_id) {
                            send(Event::Trouble(error.to_string()));
                        }
                    }
                    QueueEntryStatus::PermanentlyFailed { reason } => {
                        send(Event::Refused(entry.submission_id, reason, None));
                    }
                }
            }
        }
        Err(error) => send(Event::Trouble(error.to_string())),
    }
}

fn resume_images(client: &mut ImageClient, send: &dyn Fn(Event)) {
    let state = match client.queue_state() {
        Ok(state) => state,
        Err(error) => return send(Event::Trouble(error.to_string())),
    };
    unreadable(state.corrupt.len()).into_iter().for_each(send);
    for outcome in state.finished {
        image_event(client, outcome).into_iter().for_each(send);
    }
    for entry in state.entries {
        match entry.status {
            QueueEntryStatus::Pending => {
                if let Err(error) = client.retry_now(entry.submission_id) {
                    send(Event::Trouble(error.to_string()));
                }
            }
            QueueEntryStatus::PermanentlyFailed { reason } => {
                send(refused(client, entry.submission_id, reason));
            }
        }
    }
}

fn refused(client: &ImageClient, id: SubmissionId, reason: String) -> Event {
    let draft = client
        .submission(id)
        .and_then(|saved| Draft::from_payload(&saved.payload));
    match draft {
        Some(draft) => {
            let pictures = client
                .images(id)
                .into_iter()
                .filter_map(Picture::new)
                .collect();
            let returned = Returned { draft, pictures };
            Event::Refused(id, reason, Some(Box::new(returned)))
        }
        None => Event::Trouble(format!("the server refused it: {reason}.")),
    }
}

fn event(outcome: DeliveryOutcome) -> Option<Event> {
    Some(match outcome {
        DeliveryOutcome::Delivered(receipt) => {
            Event::Delivered(receipt.submission_id, Some(receipt.receipt_id), None)
        }
        DeliveryOutcome::RetryScheduled { submission_id, .. } => {
            Event::Waiting(submission_id, false)
        }
        DeliveryOutcome::PermanentlyFailed {
            submission_id,
            error,
        } => Event::Refused(submission_id, error.to_string(), None),
        DeliveryOutcome::Expired(id) => Event::Expired(id),
        DeliveryOutcome::NotDue(_) => return None,
    })
}

fn image_event(client: &ImageClient, outcome: ImageOutcome) -> Option<Event> {
    Some(match outcome {
        ImageOutcome::Delivered {
            submission_id,
            receipt_id,
            images_sent,
            images_total,
        } => Event::Delivered(submission_id, receipt_id, Some((images_sent, images_total))),
        ImageOutcome::Waiting {
            submission_id,
            text_delivered,
            ..
        } => Event::Waiting(submission_id, text_delivered),
        ImageOutcome::Refused {
            submission_id,
            reason,
        } => refused(client, submission_id, reason),
        ImageOutcome::Expired(id) => Event::Expired(id),
        ImageOutcome::NotDue(_) => return None,
    })
}
