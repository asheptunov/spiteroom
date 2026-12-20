//! Background panic discovery, queue reconciliation, and delivery.

#[path = "panic_archive.rs"]
mod archive;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use egui::Context;
use rpe_intake::{
    BackoffPolicy, DeliveryOutcome, PanicLog, PanicRecoveryPolicy, PanicRecoveryStore, SpoolPolicy,
    SpoolStore, Submission, SubmissionClient, SubmissionId, SystemClock, UreqTransport,
    XorShiftJitter,
};

#[derive(Clone)]
pub(super) struct WorkerConfig {
    pub data_dir: PathBuf,
    pub endpoint_override: Option<String>,
}

#[derive(Debug)]
pub(super) enum Command {
    Send {
        source_file: String,
        submission: Box<Submission>,
    },
    ReviewArchive(String),
    Archive(String, bool),
    Dismiss(String),
    Delete(String),
}

pub(super) enum Event {
    Snapshot {
        pending: Vec<PanicLog>,
        archive: Vec<String>,
        queued: usize,
        corrupt_records: usize,
        pruned_logs: usize,
    },
    Archived(Box<PanicLog>),
    Delivered,
    RetryScheduled,
    PermanentlyFailed(String),
    Error(String),
}

pub(super) struct PanicWorker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl PanicWorker {
    pub fn spawn(config: WorkerConfig, ctx: Context) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        thread::spawn(move || run(config, command_rx, event_tx, ctx));
        Self {
            commands: command_tx,
            events: event_rx,
        }
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "panic recovery worker stopped".to_owned())
    }

    pub fn poll(&self) -> Option<Event> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => None,
        }
    }

    #[cfg(test)]
    pub fn hand_driven() -> (Self, Receiver<Command>, Sender<Event>) {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        (
            Self {
                commands: command_tx,
                events: event_rx,
            },
            command_rx,
            event_tx,
        )
    }
}

type Client = SubmissionClient<UreqTransport, SystemClock, XorShiftJitter>;

fn run(config: WorkerConfig, commands: Receiver<Command>, events: Sender<Event>, ctx: Context) {
    let store = PanicRecoveryStore::new(&config.data_dir, PanicRecoveryPolicy::default());
    let endpoint = rpe_intake::resolve_endpoint(config.endpoint_override.as_deref());
    let transport = match UreqTransport::new(endpoint, Duration::from_secs(15)) {
        Ok(transport) => transport,
        Err(error) => {
            send(&events, &ctx, Event::Error(error.to_string()));
            return;
        }
    };
    let spool = SpoolStore::new(
        config.data_dir.join("intake").join("spool"),
        SpoolPolicy::default(),
    );
    let mut client = SubmissionClient::new(
        spool,
        transport,
        SystemClock,
        XorShiftJitter::from_system(),
        BackoffPolicy::default(),
    );

    if let Err(error) = reconcile(&store, &mut client, &events, &ctx) {
        send(&events, &ctx, Event::Error(error));
    }
    loop {
        match commands.recv_timeout(Duration::from_secs(1)) {
            Ok(command) => {
                if let Err(error) = handle(command, &store, &mut client, &events, &ctx) {
                    send(&events, &ctx, Event::Error(error));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Err(error) = deliver_due(&store, &mut client, &events, &ctx) {
                    send(&events, &ctx, Event::Error(error));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn handle(
    command: Command,
    store: &PanicRecoveryStore,
    client: &mut Client,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    match command {
        Command::Send {
            source_file,
            submission,
        } => {
            let source_file = if let Some(base) = source_file.strip_suffix(".dismissed") {
                archive::edit(store, &source_file, true)?;
                format!("{base}.json")
            } else {
                source_file
            };
            let submission = *submission;
            store
                .persist_queued(&source_file, &submission, Utc::now())
                .map_err(|error| error.to_string())?;
            client
                .enqueue(&submission)
                .map_err(|error| error.to_string())?;
            let outcome = client
                .attempt(submission.submission_id)
                .map_err(|error| error.to_string())?;
            apply_outcomes(
                store,
                client,
                vec![outcome],
                BTreeMap::from([(submission.submission_id, source_file)]),
                events,
                ctx,
            )?;
        }
        Command::ReviewArchive(name) => {
            send(
                events,
                ctx,
                Event::Archived(Box::new(archive::read(store, name)?)),
            );
            return Ok(());
        }
        Command::Archive(name, restore) => archive::edit(store, &name, restore)?,
        Command::Dismiss(source_file) => store
            .dismiss(&source_file)
            .map_err(|error| error.to_string())?,
        Command::Delete(source_file) => store
            .delete(&source_file)
            .map_err(|error| error.to_string())?,
    }
    publish_snapshot(store, events, ctx)
}

fn reconcile(
    store: &PanicRecoveryStore,
    client: &mut Client,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    let snapshot = store
        .recover(Utc::now())
        .map_err(|error| error.to_string())?;
    for queued in &snapshot.queued {
        client
            .enqueue(&queued.submission)
            .map_err(|error| error.to_string())?;
    }
    deliver_due_from_snapshot(store, client, snapshot.queued, events, ctx)?;
    publish_snapshot(store, events, ctx)
}

fn deliver_due(
    store: &PanicRecoveryStore,
    client: &mut Client,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    let snapshot = store
        .recover(Utc::now())
        .map_err(|error| error.to_string())?;
    deliver_due_from_snapshot(store, client, snapshot.queued, events, ctx)
}

fn deliver_due_from_snapshot(
    store: &PanicRecoveryStore,
    client: &mut Client,
    queued: Vec<rpe_intake::QueuedPanic>,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    let sources = queued
        .into_iter()
        .map(|queued| (queued.submission.submission_id, queued.source_file))
        .collect();
    let outcomes = client.process_due().map_err(|error| error.to_string())?;
    let changed = apply_outcomes(store, client, outcomes, sources, events, ctx)?;
    if changed {
        publish_snapshot(store, events, ctx)?;
    }
    Ok(())
}

fn apply_outcomes(
    store: &PanicRecoveryStore,
    client: &mut Client,
    outcomes: Vec<DeliveryOutcome>,
    sources: BTreeMap<SubmissionId, String>,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<bool, String> {
    let mut changed = false;
    for outcome in outcomes {
        match outcome {
            DeliveryOutcome::Delivered(receipt) => {
                let Some(source) = sources.get(&receipt.submission_id) else {
                    continue;
                };
                store
                    .mark_delivered(source, receipt.submission_id)
                    .map_err(|error| error.to_string())?;
                send(events, ctx, Event::Delivered);
                changed = true;
            }
            DeliveryOutcome::RetryScheduled { submission_id, .. }
                if sources.contains_key(&submission_id) =>
            {
                send(events, ctx, Event::RetryScheduled);
            }
            DeliveryOutcome::PermanentlyFailed {
                submission_id,
                error,
            } => {
                if !sources.contains_key(&submission_id) {
                    continue;
                }
                client
                    .delete(submission_id)
                    .map_err(|error| error.to_string())?;
                store
                    .release_queued(submission_id)
                    .map_err(|error| error.to_string())?;
                send(events, ctx, Event::PermanentlyFailed(error.to_string()));
                changed = true;
            }
            DeliveryOutcome::Expired(submission_id) => {
                if !sources.contains_key(&submission_id) {
                    continue;
                }
                store
                    .release_queued(submission_id)
                    .map_err(|error| error.to_string())?;
                send(
                    events,
                    ctx,
                    Event::PermanentlyFailed("the queued crash report expired".into()),
                );
                changed = true;
            }
            DeliveryOutcome::RetryScheduled { .. } | DeliveryOutcome::NotDue(_) => {}
        }
    }
    Ok(changed)
}

fn publish_snapshot(
    store: &PanicRecoveryStore,
    events: &Sender<Event>,
    ctx: &Context,
) -> Result<(), String> {
    let snapshot = store
        .recover(Utc::now())
        .map_err(|error| error.to_string())?;
    send(
        events,
        ctx,
        Event::Snapshot {
            pending: snapshot.pending,
            archive: archive::files(store),
            queued: snapshot.queued.len(),
            corrupt_records: snapshot.corrupt_queue_records.len(),
            pruned_logs: snapshot.pruned_logs,
        },
    );
    Ok(())
}

fn send(events: &Sender<Event>, ctx: &Context, event: Event) {
    let _ = events.send(event);
    ctx.request_repaint();
}
