//! Delivers the saved feedback reports in the background.
//!
//! The reports live in their own spool. The crash report worker drains
//! `intake/spool` and ignores outcomes it doesn't know.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use egui::Context;
use rpe_intake::{
    BackoffPolicy, DeliveryOutcome, QueueEntryStatus, SpoolPolicy, SpoolStore, SubmissionClient,
    SubmissionId, SystemClock, UreqTransport, XorShiftJitter,
};

pub(super) fn spool(data_dir: &Path) -> SpoolStore {
    SpoolStore::new(
        data_dir.join("intake").join("feedback"),
        SpoolPolicy::default(),
    )
}

#[derive(Debug)]
pub(super) enum Event {
    /// The report and its receipt ID.
    Delivered(SubmissionId, String),
    /// Not delivered yet. It will be tried again.
    Waiting(SubmissionId),
    /// The server will never take it. The report stays saved until the text is
    /// back in the window.
    Refused(SubmissionId, String),
    Expired(SubmissionId),
    Trouble(String),
}

pub(super) struct Worker {
    wake: Sender<()>,
    events: Receiver<Event>,
}

impl Worker {
    pub(super) fn spawn(data_dir: PathBuf, endpoint: String, ctx: Context) -> Self {
        // Tests talk to their own server on this computer and nothing else.
        assert!(
            !cfg!(test) || endpoint.starts_with("http://127.0.0.1:"),
            "a test tried to send feedback to {endpoint}"
        );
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
    let transport = match UreqTransport::new(endpoint, Duration::from_secs(15)) {
        Ok(transport) => transport,
        Err(error) => return send(Event::Trouble(error.to_string())),
    };
    let mut client = SubmissionClient::new(
        spool(data_dir),
        transport,
        SystemClock,
        XorShiftJitter::from_system(),
        BackoffPolicy::default(),
    );
    // A new start is a new chance, whatever the last backoff said.
    match client.queue_state() {
        Ok(state) => {
            if !state.corrupt.is_empty() {
                send(Event::Trouble(match state.corrupt.len() {
                    1 => "a saved report couldn't be read.".into(),
                    n => format!("{n} saved reports couldn't be read."),
                }));
            }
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
                        send(Event::Refused(entry.submission_id, reason));
                    }
                }
            }
        }
        Err(error) => send(Event::Trouble(error.to_string())),
    }
    loop {
        match client.process_due() {
            Ok(outcomes) => outcomes.into_iter().filter_map(event).for_each(send),
            Err(error) => send(Event::Trouble(error.to_string())),
        }
        if woken.recv_timeout(Duration::from_secs(2)) == Err(mpsc::RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

fn event(outcome: DeliveryOutcome) -> Option<Event> {
    Some(match outcome {
        DeliveryOutcome::Delivered(receipt) => {
            Event::Delivered(receipt.submission_id, receipt.receipt_id)
        }
        DeliveryOutcome::RetryScheduled { submission_id, .. } => Event::Waiting(submission_id),
        DeliveryOutcome::PermanentlyFailed {
            submission_id,
            error,
        } => Event::Refused(submission_id, error.to_string()),
        DeliveryOutcome::Expired(id) => Event::Expired(id),
        DeliveryOutcome::NotDue(_) => return None,
    })
}
