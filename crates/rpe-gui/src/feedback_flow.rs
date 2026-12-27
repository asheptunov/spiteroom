//! Send Feedback: the draft, and what has happened to the reports sent from it.

use std::collections::HashSet;
use std::path::PathBuf;

use chrono::Utc;
use egui::Context;
use rpe_intake::SubmissionId;

#[path = "feedback_log.rs"]
mod log;
#[path = "feedback_report.rs"]
mod report;
#[path = "feedback_window.rs"]
mod window;
#[path = "feedback_worker.rs"]
mod worker;

pub(crate) use window::{classic_menu_items, menu_item, settings_row};

use report::Draft;
use worker::{Event, Worker};

struct Config {
    data_dir: PathBuf,
    endpoint: String,
    build_sha: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Editing,
    Sending(SubmissionId),
    /// Saved on this computer and waiting for another attempt.
    Saved(SubmissionId),
    Sent(String),
}

#[derive(Default)]
pub(crate) struct FeedbackFlow {
    config: Option<Config>,
    worker: Option<Worker>,
    open: bool,
    /// Put the keyboard in the title on the next frame.
    focus: bool,
    draft: Draft,
    /// Text that did not fit the title, the description, the email address.
    full: [bool; 3],
    /// The part of the app log that can go with a problem, as shown.
    log: Option<String>,
    log_read: bool,
    log_shown: bool,
    phase: Phase,
    /// Something the person should read in the window.
    notice: Option<String>,
    /// An earlier report that has since gone out.
    delivered: Option<String>,
    /// Reports the server refused, with the reason, still saved on disk.
    refused: Vec<(SubmissionId, String)>,
    waiting: HashSet<SubmissionId>,
}

impl FeedbackFlow {
    pub(crate) fn new(data_dir: PathBuf, endpoint: String, build_sha: String) -> Self {
        Self {
            config: Some(Config {
                data_dir,
                endpoint,
                build_sha,
            }),
            ..Self::default()
        }
    }

    pub(crate) fn production() -> Self {
        // The discard port: a test build never knows the real address.
        let endpoint = if cfg!(test) {
            "http://127.0.0.1:9".into()
        } else {
            rpe_intake::resolve_endpoint(None)
        };
        Self::new(
            crate::app_paths::data_dir(),
            endpoint,
            env!("RPE_GIT_SHA").into(),
        )
    }

    pub(crate) fn open(&mut self) {
        self.open = true;
        self.focus = true;
        self.log_read = false;
    }

    /// Read the log once each time the window opens, so that what is shown is
    /// what gets sent.
    fn read_log(&mut self, ctx: &Context) {
        if !std::mem::replace(&mut self.log_read, true) {
            self.log = self.config.as_ref().and_then(|config| {
                log::excerpt(
                    &crate::logging::log_file(&config.data_dir.join("logs")),
                    &log::about(ctx),
                    &super::redaction_context(),
                    report::LOG_BYTES,
                )
            });
        }
    }

    /// Closing keeps a draft. A finished report gives way to a new one.
    fn close(&mut self) {
        self.open = false;
        self.delivered = None;
        if matches!(self.phase, Phase::Saved(_) | Phase::Sent(_)) {
            self.start_over();
        }
    }

    fn start_over(&mut self) {
        self.phase = Phase::Editing;
        self.draft = Draft {
            kind: self.draft.kind,
            ..Draft::default()
        };
        self.full = [false; 3];
        self.notice = None;
        self.delivered = None;
        self.focus = true;
        self.log_read = false;
    }

    /// Why Send is unavailable.
    fn blocker(&self) -> Option<&'static str> {
        match &self.config {
            None => Some("Sending isn't available."),
            Some(config) if !report::usable_build(&config.build_sha) => Some(
                "This copy of Spiteroom has no build ID, so it can't send feedback. \
                 Install the latest release and try again.",
            ),
            Some(_) => self.draft.missing(),
        }
    }

    /// Save the report before anything else, so quitting can't lose it.
    fn send(&mut self) {
        if self.phase != Phase::Editing || self.blocker().is_some() {
            return;
        }
        let Some(config) = &self.config else { return };
        let submission = self
            .draft
            .submission(&config.build_sha, self.log.as_deref());
        match worker::spool(&config.data_dir).enqueue(&submission, Utc::now()) {
            Ok(id) => {
                self.phase = Phase::Sending(id);
                self.notice = None;
                if let Some(worker) = &self.worker {
                    worker.wake();
                }
            }
            Err(error) => {
                self.notice = Some(format!(
                    "Couldn't save your feedback on this computer: {error}"
                ));
            }
        }
    }

    fn ensure_started(&mut self, ctx: &Context) {
        if self.worker.is_none() {
            self.worker = self.config.as_ref().map(|config| {
                Worker::spawn(
                    config.data_dir.clone(),
                    config.endpoint.clone(),
                    ctx.clone(),
                )
            });
        }
    }

    pub(crate) fn ui(&mut self, ctx: &Context, status: &mut String) {
        self.ensure_started(ctx);
        while let Some(event) = self.worker.as_ref().and_then(Worker::poll) {
            if let Some(news) = self.apply(event) {
                // The window says this itself while it is open.
                if !self.open {
                    *status = news;
                }
            }
        }
        if self.open {
            self.take_back_refused();
            self.read_log(ctx);
            window::show(self, ctx);
        }
    }

    /// Returns what to say in the status line.
    fn apply(&mut self, event: Event) -> Option<String> {
        let current = match self.phase {
            Phase::Sending(id) | Phase::Saved(id) => Some(id),
            _ => None,
        };
        match event {
            Event::Delivered(id, receipt) => {
                self.waiting.remove(&id);
                let news = format!("Feedback sent. Receipt ID: {receipt}");
                if current == Some(id) {
                    self.phase = Phase::Sent(receipt);
                    self.notice = None;
                } else {
                    self.delivered = Some(news.clone());
                }
                Some(news)
            }
            Event::Waiting(id) => {
                let first = self.waiting.insert(id);
                if current == Some(id) {
                    self.phase = Phase::Saved(id);
                }
                first.then(|| "Feedback saved. Spiteroom will try to send it again.".into())
            }
            Event::Refused(id, reason) => {
                self.waiting.remove(&id);
                self.refused.push((id, reason));
                if current == Some(id) {
                    self.phase = Phase::Editing;
                }
                Some("Your feedback wasn't sent. Open Send Feedback to see why.".into())
            }
            Event::Expired(id) => {
                self.waiting.remove(&id);
                let news = "Removed feedback that couldn't be sent for 30 days.".to_owned();
                if current == Some(id) {
                    self.phase = Phase::Editing;
                }
                self.notice = Some(news.clone());
                Some(news)
            }
            Event::Trouble(error) => {
                // The report is on disk whatever went wrong with the sending.
                if let Phase::Sending(id) = self.phase {
                    self.phase = Phase::Saved(id);
                }
                self.notice = Some(format!("Couldn't send feedback: {error}"));
                self.notice.clone()
            }
        }
    }

    /// Put a refused report's text back in the form, unless something else is
    /// being written there. It stays saved until then.
    fn take_back_refused(&mut self) {
        let Some(config) = &self.config else { return };
        if self.phase != Phase::Editing {
            return;
        }
        let store = worker::spool(&config.data_dir);
        let found = self.refused.iter().position(|(id, _)| {
            let saved = store.submission(*id, Utc::now()).ok().flatten();
            let saved = saved.and_then(|s| Draft::from_payload(&s.payload));
            saved.is_some_and(|saved| {
                let fits = self.draft.is_empty() || self.draft.same_report(&saved);
                if fits {
                    self.draft = saved;
                }
                fits
            })
        });
        let Some(found) = found else { return };
        let (id, reason) = self.refused.remove(found);
        self.notice = Some(format!(
            "Your feedback wasn't sent. The server refused it: {reason}."
        ));
        if let Err(error) = store.delete(id) {
            self.notice = Some(format!("Couldn't remove the saved copy: {error}"));
        }
    }
}

/// The global shortcut, unassigned unless the person assigns one.
pub(crate) fn shortcut(app: &mut crate::RpeApp, action: crate::keymap::Action) {
    if action == crate::keymap::Action::SendFeedback {
        app.support_flow.feedback.open();
    }
}

#[cfg(test)]
#[path = "feedback_tests.rs"]
mod tests;
