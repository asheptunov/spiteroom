use super::edit_history::{process_choice::Target, EditHistory};
use eframe::egui::{self, Button, Context, Ui};
use rpe_catalog::v2_choice::Progress;
use rpe_core::{ProcessVersion, Profile};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub struct ProcessUi {
    open: bool,
    opening: bool,
    restore_focus: bool,
    target: Option<Target>,
    job: Option<Receiver<Event>>,
    progress: Option<Progress>,
    reload_pending: bool,
    error: Option<String>,
}

enum Event {
    Progress(Progress),
    Done(Result<(), String>),
}

impl ProcessUi {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn controls(&mut self, ui: &mut Ui, history: &mut EditHistory) {
        let v1 = history.working().process_version == ProcessVersion::V1;
        ui.horizontal(|ui| {
            ui.label(if v1 { "Process V1" } else { "Processing" });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if v1 {
                    let button =
                        ui.add_enabled(history.can_switch_process(), Button::new("Upgrade to V2…"));
                    if self.restore_focus {
                        button.request_focus();
                        self.restore_focus = false;
                    }
                    if button.clicked() {
                        self.open(history);
                    }
                } else {
                    ui.label("V2");
                }
            });
        });
        if !self.open && !history.save_failed() {
            profiles(ui, history);
        }
    }

    fn open(&mut self, history: &mut EditHistory) {
        self.open = true;
        self.opening = true;
        self.target = None;
        self.reload_pending = false;
        self.error = None;
        match history.process_target() {
            Ok(target) => self.target = Some(target),
            Err(_) if history.save_failed() => {
                self.open = false;
                self.restore_focus = true;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn start(&mut self, ctx: &Context) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let (send, receive) = mpsc::channel();
        let repaint = ctx.clone();
        self.job = Some(receive);
        self.progress = None;
        self.error = None;
        std::thread::spawn(move || {
            let result = target.switch(&mut |progress| {
                let _ = send.send(Event::Progress(progress));
                repaint.request_repaint();
            });
            let _ = send.send(Event::Done(result));
            repaint.request_repaint();
        });
    }

    fn poll(&mut self) -> Option<Result<(), String>> {
        let job = self.job.as_ref()?;
        loop {
            match job.try_recv() {
                Ok(Event::Progress(progress)) => self.progress = Some(progress),
                Ok(Event::Done(result)) => return Some(result),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    return Some(Err(
                        "The upgrade was interrupted. Reopen the photo to check its version."
                            .into(),
                    ));
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, history: &mut EditHistory) -> bool {
        if !self.open || history.save_failed() {
            return false;
        }
        if let Some(result) = self.poll() {
            self.job = None;
            match result {
                Ok(()) => {
                    self.reload_pending = true;
                    if self.reload(history) {
                        return true;
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        let mut close = false;
        let mut confirm = false;
        let busy = self.job.is_some();
        let reload_pending = self.reload_pending;
        let modal = super::tablet::dialog("process upgrade", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(180.0, 410.0));
            ui.horizontal(|ui| {
                ui.heading(if busy { "Upgrading to V2" } else { "Upgrade to V2?" });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = super::tablet::controls::dialog_close(ui, !busy && !reload_pending);
                });
            });
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match self.progress {
                        Some(Progress::Backup(_, _)) => "Backing up the catalog…",
                        _ => "Upgrading the photo…",
                    });
                });
                return;
            }
            if reload_pending {
                ui.label("The upgrade was saved. Could not open the updated photo.");
                if let Some(error) = &self.error {
                    ui.label(error);
                }
                confirm = ui.button("Retry opening photo").clicked();
                return;
            }
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 190.0).max(65.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label("V2 shows more fine detail and changes how light, color and noise adjustments work. The photo’s appearance may change.");
                    if let Some(target) = &self.target {
                        if target.edited {
                            ui.label("The edited photo will get a new V2 version. Find your earlier edit in Versions.");
                        }
                        if target.backs_up_catalog {
                            ui.label("The catalog will be backed up and updated. Older versions of Spiteroom may be unable to open it.");
                        }
                    }
                    if let Some(error) = &self.error {
                        ui.label(error);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                let cancel = ui.button("Cancel");
                if self.opening {
                    cancel.request_focus();
                    self.opening = false;
                }
                close |= cancel.clicked();
                confirm = ui.add_enabled(self.target.is_some(), Button::new("Upgrade this photo")).clicked();
            });
        });
        if busy {
            return false;
        }
        if reload_pending {
            return confirm && self.reload(history);
        }
        if close || modal.should_close() {
            self.open = false;
            self.restore_focus = true;
        } else if confirm {
            self.start(ctx);
        }
        false
    }

    fn reload(&mut self, history: &mut EditHistory) -> bool {
        match history.reload_process() {
            Ok(()) => {
                self.open = false;
                self.reload_pending = false;
                true
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }
}

fn profiles(ui: &mut Ui, history: &mut EditHistory) {
    let before = history.working().profile;
    let mut choice = before;
    ui.horizontal(|ui| {
        let help = "Choose the starting colors and tones for this photo.";
        ui.label("Profile").on_hover_text(help);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt("camera-profile")
                .width(ui.available_width().min(192.0))
                .selected_text(profile_name(choice))
                .show_ui(ui, |ui| {
                    for profile in Profile::ALL {
                        let response =
                            ui.selectable_value(&mut choice, profile, profile_name(profile));
                        let description = match profile {
                            Profile::Camera => "Use the camera’s default colors and contrast.",
                            Profile::Monochrome => "Convert the photo to black and white.",
                            Profile::Linear => "Start with a flat tone response.",
                            Profile::Dcp(_) => unreachable!(),
                        };
                        if response.has_focus() {
                            response.show_tooltip_text(description);
                        }
                        response.on_hover_text(description);
                    }
                })
                .response
                .on_hover_text(help);
        });
    });
    if choice != before {
        apply_profile(history, choice);
    }
}

fn apply_profile(history: &mut EditHistory, choice: Profile) -> bool {
    if !history.commit() {
        return false;
    }
    history.working_mut().set_profile(choice);
    history.commit()
}

fn profile_name(profile: Profile) -> &'static str {
    match profile {
        Profile::Camera => "Camera default",
        Profile::Monochrome => "Monochrome (B&W)",
        Profile::Linear => "Linear (none)",
        Profile::Dcp(_) => "Local camera profile",
    }
}

#[cfg(test)]
#[path = "process_ui_tests.rs"]
mod tests;
