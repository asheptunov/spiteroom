//! `impl RpeApp` methods for the passive "update available" notice (#181).
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

use crate::update_notice;

#[path = "ui_release_notes.rs"]
mod release_notes;

impl RpeApp {
    /// Passive, non-modal "update available" notice (#181's acceptance
    /// criterion: never a modal on launch). Shown top-right whenever the last
    /// finished check found a newer release that hasn't been dismissed —
    /// whether that check was the silent startup auto-check or a manual one,
    /// so a manual "Check now" that finds an update also gets the same
    /// affordances instead of only living in the Updates tab.
    ///
    /// The notice carries the same primary action as the Updates tab — a
    /// one-click "Install update" — so the update never requires a detour
    /// through Settings. It stays up until the user installs, opens the
    /// release page, or dismisses it, because an update is a standing fact
    /// about the app rather than a transient event like a cull confirmation.
    /// Whether the Settings overlay is open on its Updates tab — the surface
    /// that renders the same notice and the same shared installer progress.
    fn settings_overlay_shows_updates(&self) -> bool {
        self.overlays
            .settings
            .as_ref()
            .is_some_and(|overlay| overlay.tab == SettingsTab::Updates)
    }

    pub(crate) fn update_toast_ui(&mut self, ctx: &egui::Context) {
        let Some(UpdateCheckOutcome::Available { version, release }) = &self.update_flow.last_check
        else {
            return;
        };
        let installing = self.update_flow.installer.is_busy();
        // A download in flight keeps the notice up even if this version was
        // dismissed: `pump_update_install` will hand off to the OS installer
        // and close the app when it lands, so the run must stay visible right
        // up to that moment rather than finishing invisibly.
        if !installing
            && settings::is_dismissed(version, self.update_flow.state.skipped_version.as_deref())
        {
            return;
        }
        // The installer is one shared object, so two surfaces rendering it
        // would show two indicators counting the same bytes. The Settings
        // Updates tab owns the notice when open; in New UI, Settings is a
        // full-window modal page covering the workspace, so the toast stands
        // down over any Settings tab just like background progress and notices.
        let gallery = v2::enabled(ctx);
        if self.settings_overlay_shows_updates() || (gallery && self.overlays.settings.is_some()) {
            return;
        }
        let version = *version;
        let release = release.clone();
        let notes = self.update_flow.last_notes.clone();
        let expand_key = egui::Id::new(("update_toast_expanded", version.to_string()));
        let mut expanded =
            notes.is_some() && ctx.data(|d| d.get_temp::<bool>(expand_key).unwrap_or(false));

        let mut open_release_page = false;
        let mut dismiss = false;
        let mut install = false;
        let mut area = egui::Area::new(egui::Id::new("update_toast")).anchor(
            egui::Align2::RIGHT_TOP,
            if gallery {
                egui::vec2(-20.0, 74.0)
            } else {
                egui::vec2(-12.0, 12.0)
            },
        );
        if gallery {
            area = area.order(egui::Order::Foreground);
        }
        area.show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(if gallery { 14 } else { 8 })
                .corner_radius(v2::rounding(ctx, 16))
                .fill(v2::glass_color(ctx, 241))
                .show(ui, |ui| {
                    // A fixed width, not just a max: the title row right-aligns
                    // the close button against the frame edge, which needs a width that
                    // does not shrink to fit the content.
                    let width = if gallery {
                        (ctx.content_rect().width() - 70.0).clamp(120.0, 360.0)
                    } else if notes.is_some() {
                        340.0
                    } else {
                        300.0
                    };
                    ui.set_width(width);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                update_notice::accent(ui.visuals()),
                                egui::RichText::new(format!("Update available: v{version}"))
                                    .strong(),
                            );
                            // Right-aligned controls so the title and dismiss/expand
                            // affordances sit at the frame's two edges.
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    // Disabled mid-install: dismissing cannot
                                    // stop a download that still ends in a
                                    // hand-off to the OS installer, so offering
                                    // it would imply a cancel that does not
                                    // exist.
                                    let close = ui
                                        .add_enabled_ui(!installing, |ui| {
                                            v2::icon(ui, "Dismiss update notice", "close")
                                        })
                                        .inner;
                                    if installing {
                                        close.on_disabled_hover_text(
                                            "Wait for the download to finish. Installation will start automatically.",
                                        );
                                    } else if close.clicked() {
                                        dismiss = true;
                                    }
                                    if notes.is_some() {
                                        let (label, glyph) = if expanded {
                                            ("Hide what’s new", "up")
                                        } else {
                                            ("Show what’s new", "down")
                                        };
                                        if v2::icon(ui, label, glyph).clicked() {
                                            expanded = !expanded;
                                            ui.ctx()
                                                .data_mut(|d| d.insert_temp(expand_key, expanded));
                                        }
                                    }
                                },
                            );
                        });
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            let (install_clicked, release_clicked) =
                                update_actions(ui, installing, "update_toast");
                            install |= install_clicked;
                            open_release_page |= release_clicked;
                        });
                        self.update_flow.installer.render_status(ui);
                        if expanded {
                            if let Some(notes) = &notes {
                                ui.add_space(8.0);
                                // Leave room for the title and buttons.
                                let height =
                                    (ctx.content_rect().height() - 220.0).clamp(48.0, 220.0);
                                release_notes::show(ui, notes, "update_toast", height);
                            }
                        }
                    });
                });
        });

        if install {
            self.start_update_install(ctx, release.clone());
        }
        if open_release_page {
            if let Err(e) = platform::open_url(&release.html_url) {
                self.status = format!("Couldn't open release page: {e}");
            }
        }
        if dismiss {
            self.dismiss_update(&version);
        }
    }
}

/// What the Updates tab's callout asks the Settings overlay to do.
pub(crate) struct Choice {
    pub install: bool,
    pub release_page: bool,
}

/// The Updates tab's "Update available" block. The actions come before the
/// notes, so long notes never push them out of the window.
pub(crate) fn update_callout(
    ui: &mut egui::Ui,
    version: &rpe_update::Version,
    notes: Option<&rpe_update::Notes>,
    installer: &mut update_install::UpdateInstaller,
) -> Choice {
    let mut choice = Choice {
        install: false,
        release_page: false,
    };
    let gallery = v2::enabled(ui.ctx());
    let frame = if gallery {
        egui::Frame::NONE
            .fill(update_notice::callout_fill(ui.visuals()))
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(v2::rounding(ui.ctx(), 16))
            .inner_margin(14)
    } else {
        egui::Frame::group(ui.style()).inner_margin(10)
    };
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            let title = egui::RichText::new(format!("Update available: v{version}")).strong();
            let wide = ui.available_width() >= if gallery { 520.0 } else { 420.0 };
            if wide {
                ui.horizontal(|ui| {
                    ui.colored_label(update_notice::accent(ui.visuals()), title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        (choice.install, choice.release_page) =
                            update_actions_rtl(ui, installer.is_busy(), "settings_updates");
                    });
                });
            } else {
                ui.colored_label(update_notice::accent(ui.visuals()), title);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    (choice.install, choice.release_page) =
                        update_actions(ui, installer.is_busy(), "settings_updates");
                });
            }
            installer.render_status(ui);
            if let Some(notes) = notes {
                ui.add_space(10.0);
                let height = (ui.ctx().content_rect().height() * 0.3).clamp(48.0, 220.0);
                release_notes::show(ui, notes, "settings_updates", height);
            }
        });
    });
    choice
}

/// The shared "Install update" / "View release page" action row, drawn
/// identically in the toast and the Updates tab so the two never drift in
/// wording or in which platforms can install.
///
/// Returns `(install_clicked, release_page_clicked)`. `id_salt` distinguishes
/// the two call sites, which can be on screen at the same time.
pub(crate) fn update_actions(ui: &mut egui::Ui, installing: bool, id_salt: &str) -> (bool, bool) {
    let install_clicked = install_button(ui, installing, id_salt);
    let release_clicked = release_page_button(ui, id_salt);
    (install_clicked, release_clicked)
}

/// Same pair in a right-to-left row so the visual left-to-right order stays
/// "Install update", then "View release page".
fn update_actions_rtl(ui: &mut egui::Ui, installing: bool, id_salt: &str) -> (bool, bool) {
    let release_clicked = release_page_button(ui, id_salt);
    let install_clicked = install_button(ui, installing, id_salt);
    (install_clicked, release_clicked)
}

fn install_button(ui: &mut egui::Ui, installing: bool, id_salt: &str) -> bool {
    // One-click install is implemented on Windows (#183) and macOS (#184). On
    // other platforms we still offer the manual path via the release page, so
    // the button is present but disabled with a reason.
    let supported = update_install::install_supported();
    let install_btn = ui
        .push_id(id_salt, |ui| {
            ui.add_enabled(
                supported && !installing,
                egui::Button::new("Install update"),
            )
        })
        .inner;
    let install_btn = if supported {
        install_btn.on_hover_text("Download, verify, and install the update, then restart")
    } else {
        install_btn.on_disabled_hover_text("Install this update from the release page")
    };
    install_btn.clicked()
}

fn release_page_button(ui: &mut egui::Ui, id_salt: &str) -> bool {
    ui.push_id(id_salt, |ui| ui.button("View release page"))
        .inner
        .clicked()
}
