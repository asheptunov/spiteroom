//! Non-modal next-launch panic review and send UI.

#[path = "panic_reports.rs"]
mod reports;
use reports::{metadata_row, readonly_text};
use std::path::PathBuf;

use chrono::Utc;
use rpe_intake::{
    Consent, PanicLog, PanicReport, Payload, Submission, SubmissionId, UtcTimestamp,
    MAX_LONG_TEXT_BYTES,
};

use crate::panic_worker::{Command, Event, PanicWorker, WorkerConfig};

#[derive(Clone, Debug)]
pub(crate) struct PanicReview {
    source_file: String,
    captured_at: String,
    app_version: String,
    build_sha: String,
    platform: String,
    architecture: String,
    summary: String,
    panic_message: String,
    capture: Option<rpe_intake::PanicCapture>,
    problem: Option<String>,
}

impl PanicReview {
    fn from_log(log: PanicLog, redaction: &rpe_diagnostics::RedactionContext) -> Self {
        let Some(capture) = log.capture else {
            return Self {
                source_file: log.file_name,
                captured_at: "Unavailable".into(),
                app_version: "Unavailable".into(),
                build_sha: "Unavailable".into(),
                platform: "Unavailable".into(),
                architecture: "Unavailable".into(),
                summary: "Unavailable".into(),
                panic_message: "Unavailable".into(),
                capture: None,
                problem: log.problem,
            };
        };
        let location = rpe_diagnostics::redact_text(&capture.location, redaction);
        let message = rpe_diagnostics::redact_text(&capture.panic_message, redaction);
        let summary = bounded_text(
            &format!("{} panic at {location}", crate::branding::APP_NAME),
            MAX_LONG_TEXT_BYTES,
        );
        let panic_message = bounded_text(
            &format!("{message}\nLocation: {location}"),
            MAX_LONG_TEXT_BYTES,
        );
        Self {
            source_file: log.file_name,
            captured_at: capture.captured_at.as_str().to_owned(),
            app_version: capture.app.version.clone(),
            build_sha: capture.app.build_sha.clone(),
            platform: platform_label(capture.platform).into(),
            architecture: architecture_label(capture.architecture).into(),
            summary,
            panic_message,
            capture: Some(capture),
            problem: log.problem,
        }
    }

    fn submission(&self) -> Option<Submission> {
        let capture = self.capture.as_ref()?;
        let now = Utc::now();
        Some(Submission::new(
            SubmissionId::new(),
            UtcTimestamp::from_datetime(now),
            capture.app.clone(),
            capture.platform,
            capture.architecture,
            Consent {
                disclosure_version: "1".into(),
                actioned_at: UtcTimestamp::from_datetime(now),
                report_content: true,
                diagnostic_attachment: false,
            },
            Payload::PanicReport(PanicReport {
                summary: self.summary.clone(),
                panic_message: self.panic_message.clone(),
                backtrace_attached: false,
            }),
            Vec::new(),
        ))
    }
}

pub(crate) struct PanicRecoveryFlow {
    config: Option<WorkerConfig>,
    worker: Option<PanicWorker>,
    pending: Vec<PanicReview>,
    archive: Vec<String>,
    review: Option<PanicReview>,
    queued: usize,
    busy: bool,
    message: Option<String>,
}

impl PanicRecoveryFlow {
    pub(crate) fn disabled() -> Self {
        Self {
            config: None,
            worker: None,
            pending: Vec::new(),
            archive: Vec::new(),
            review: None,
            queued: 0,
            busy: false,
            message: None,
        }
    }

    pub(crate) fn new(data_dir: PathBuf, endpoint_override: Option<String>) -> Self {
        Self {
            config: Some(WorkerConfig {
                data_dir,
                endpoint_override,
            }),
            ..Self::disabled()
        }
    }

    pub(crate) fn ui(&mut self, ctx: &egui::Context, app_status: &mut String, show_notice: bool) {
        self.ensure_started(ctx);
        self.poll(app_status);
        if show_notice && self.review.is_none() {
            self.notice_ui(ctx);
        }
        self.review_ui(ctx);
        if self.busy || self.queued > 0 {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    fn ensure_started(&mut self, ctx: &egui::Context) {
        if self.worker.is_none() {
            if let Some(config) = self.config.take() {
                self.worker = Some(PanicWorker::spawn(config, ctx.clone()));
            }
        }
    }

    fn poll(&mut self, app_status: &mut String) {
        while let Some(event) = self.worker.as_ref().and_then(PanicWorker::poll) {
            match event {
                Event::Snapshot {
                    archive,
                    pending,
                    queued,
                    corrupt_records,
                    pruned_logs,
                } => {
                    let redaction = crate::diagnostics::redaction_context();
                    self.pending = pending
                        .into_iter()
                        .map(|log| PanicReview::from_log(log, &redaction))
                        .collect();
                    if let Some(report) = &mut self.review {
                        if let Some(base) = report.source_file.strip_suffix(".json") {
                            let read = format!("{base}.dismissed");
                            if archive.contains(&read) {
                                report.source_file = read;
                            }
                        }
                    }
                    self.archive = archive;
                    self.queued = queued;
                    self.busy = false;
                    if corrupt_records > 0 {
                        self.message = Some(format!(
                            "{corrupt_records} saved crash delivery record(s) could not be read"
                        ));
                    } else if pruned_logs > 0 {
                        self.message = Some(format!(
                            "Removed {pruned_logs} old crash log(s) to keep local storage bounded"
                        ));
                    }
                }
                Event::Archived(log) => {
                    self.busy = false;
                    self.review = Some(PanicReview::from_log(
                        *log,
                        &crate::diagnostics::redaction_context(),
                    ));
                }
                Event::Delivered => {
                    self.message = Some("Crash report sent".into());
                    *app_status = self.message.clone().unwrap_or_default();
                }
                Event::RetryScheduled => {
                    self.message = Some(
                        "Couldn't send the crash report yet. We'll keep trying automatically."
                            .into(),
                    );
                    *app_status = self.message.clone().unwrap_or_default();
                }
                Event::PermanentlyFailed(error) => {
                    self.message = Some(format!("Crash report was not sent: {error}"));
                    *app_status = self.message.clone().unwrap_or_default();
                }
                Event::Error(error) => {
                    self.busy = false;
                    self.message = Some(format!("Crash recovery could not finish: {error}"));
                    *app_status = self.message.clone().unwrap_or_default();
                }
            }
        }
    }

    fn notice_ui(&mut self, ctx: &egui::Context) {
        let Some(next) = self.pending.first().cloned() else {
            return;
        };
        let mut review = false;
        let mut dismiss = false;
        let mut delete = false;
        egui::Area::new(egui::Id::new("panic_recovery_notice"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 92.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.horizontal(|ui| {
                        ui.heading("Unexpected shutdown");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            dismiss = ui
                                .add_enabled_ui(!self.busy, |ui| {
                                    crate::v2::icon(ui, "Dismiss", "close").clicked()
                                })
                                .inner
                        });
                    });
                    ui.label("A crash report is available. Nothing has been sent.");
                    ui.horizontal(|ui| {
                        review = ui.button("Review…").clicked();

                        delete = ui
                            .add_enabled(
                                !self.busy,
                                egui::Button::new(crate::v2::destructive(ui, "Delete"))
                                    .stroke((1., egui::Color32::LIGHT_RED)),
                            )
                            .clicked();
                    });
                    if self.pending.len() > 1 {
                        ui.weak(format!(
                            "{} additional crash report(s)",
                            self.pending.len() - 1
                        ));
                    }
                });
            });
        if review {
            self.dispatch(Command::Dismiss(next.source_file.clone()));
            self.review = Some(next);
        } else if dismiss {
            self.dispatch(Command::Dismiss(next.source_file));
        } else if delete {
            self.dispatch(Command::Delete(next.source_file));
        }
    }

    fn review_ui(&mut self, ctx: &egui::Context) {
        let Some(review) = self.review.clone() else {
            return;
        };
        let mut send_report = false;
        let mut delete = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("crash report")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.).clamp(225., 540.));
            ui.horizontal(|ui| {
                ui.heading("Review Crash Report");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = crate::v2::icon(ui, "Close report", "close").clicked()
                });
            });
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 180.).max(80.))
                .show(ui, |ui| {
                    ui.label("Only the information shown below will be sent.");
                    ui.separator();
                    egui::Grid::new("panic_report_metadata")
                        .num_columns(2)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            metadata_row(ui, "Captured", &review.captured_at);
                            metadata_row(ui, "App version", &review.app_version);
                            metadata_row(ui, "Build", &review.build_sha);
                            metadata_row(ui, "Platform", &review.platform);
                            metadata_row(ui, "Architecture", &review.architecture);
                        });
                    ui.separator();
                    ui.label("Summary");
                    readonly_text(ui, &review.summary, 2);
                    ui.label("Panic message and location");
                    readonly_text(ui, &review.panic_message, 6);
                    if let Some(problem) = &review.problem {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            format!("This log cannot be sent: {problem}"),
                        );
                    }
                    if let Some(message) = &self.message {
                        ui.label(message);
                    }
                });
            ui.horizontal_wrapped(|ui| {
                send_report = ui
                    .add_enabled(
                        !review.source_file.ends_with(".sent")
                            && review.capture.is_some()
                            && !self.busy,
                        egui::Button::new("Send crash report"),
                    )
                    .clicked();
                if ui.button(crate::ui_catalog::folder()).clicked() {
                    if let Err(e) = open::that(crate::app_paths::logs_dir()) {
                        self.message = Some(e.to_string())
                    }
                }
                delete = ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(crate::v2::destructive(ui, "Delete"))
                            .stroke((1., egui::Color32::LIGHT_RED)),
                    )
                    .clicked();
            });
        });
        if send_report {
            if let Some(submission) = review.submission() {
                self.dispatch(Command::Send {
                    source_file: review.source_file,
                    submission: Box::new(submission),
                });
                self.review = None;
            }
        } else if delete {
            self.dispatch(if review.source_file.ends_with(".json") {
                Command::Delete(review.source_file)
            } else {
                Command::Archive(review.source_file, false)
            });
            self.review = None;
        } else if modal.should_close() || close {
            self.review = None;
        }
    }

    fn dispatch(&mut self, command: Command) {
        match self.worker.as_ref().map(|worker| worker.send(command)) {
            Some(Ok(())) => {
                self.busy = true;
                self.message = None;
            }
            Some(Err(error)) => self.message = Some(error),
            None => self.message = Some("Crash recovery worker is unavailable".into()),
        }
    }
}

fn bounded_text(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn platform_label(platform: rpe_intake::Platform) -> &'static str {
    match platform {
        rpe_intake::Platform::Windows => "Windows",
        rpe_intake::Platform::Macos => "macOS",
        rpe_intake::Platform::Linux => "Linux",
    }
}

fn architecture_label(architecture: rpe_intake::Architecture) -> &'static str {
    match architecture {
        rpe_intake::Architecture::X86_64 => "x86_64",
        rpe_intake::Architecture::Aarch64 => "aarch64",
    }
}

#[cfg(test)]
mod test_support {
    use super::*;

    impl PanicRecoveryFlow {
        pub(crate) fn hand_driven(
            pending: Vec<PanicLog>,
        ) -> (
            Self,
            std::sync::mpsc::Receiver<Command>,
            std::sync::mpsc::Sender<Event>,
        ) {
            let (worker, commands, events) = PanicWorker::hand_driven();
            let redaction = rpe_diagnostics::RedactionContext::default();
            let mut flow = Self::disabled();
            flow.worker = Some(worker);
            flow.pending = pending
                .into_iter()
                .map(|log| PanicReview::from_log(log, &redaction))
                .collect();
            (flow, commands, events)
        }
    }
}
