//! `impl RpeApp` methods for the passive "update available" notice (#181).
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

use crate::update_notice;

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
        // would show two spinners counting the same bytes. The Settings
        // Updates tab is the more specific surface — when it is open, it owns
        // the notice and the toast stands down.
        if self.settings_overlay_shows_updates() {
            return;
        }
        let version = *version;
        let release = release.clone();
        let summary = self.update_flow.last_notes_summary.clone();

        let mut open_release_page = false;
        let mut dismiss = false;
        let mut install = false;
        egui::Area::new(egui::Id::new("update_toast"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    // A fixed width, not just a max: the title row right-aligns
                    // the close button against the frame edge, which needs a width that
                    // does not shrink to fit the content.
                    ui.set_width(300.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                update_notice::accent(ui.visuals()),
                                egui::RichText::new("Update available").strong(),
                            );
                            // Right-aligned close, so the title and the
                            // dismiss affordance sit at the frame's two edges
                            // instead of the close button floating mid-line.
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    // Plain ASCII "x", not a multiplication-sign
                                    // glyph: the default egui font has no glyph
                                    // for those and renders a blank box (same
                                    // idiom as the tag chips in
                                    // `ui_update_settings`). Pinned by
                                    // `update_notice`'s glyph test.
                                    //
                                    // Disabled mid-install: dismissing cannot
                                    // stop a download that still ends in a
                                    // hand-off to the OS installer, so offering
                                    // it would imply a cancel that does not
                                    // exist.
                                    let close = ui
                                        .add_enabled(!installing, egui::Button::new("x").small());
                                    let close = if installing {
                                        close.on_disabled_hover_text(
                                            "The update is downloading — it will install when                                              it finishes",
                                        )
                                    } else {
                                        close.on_hover_text(
                                            "Dismiss — stop notifying about this version",
                                        )
                                    };
                                    if close.clicked() {
                                        dismiss = true;
                                    }
                                },
                            );
                        });
                        ui.label(format!("{} v{version}", branding::APP_NAME));
                        if let Some(summary) = &summary {
                            ui.add_space(2.0);
                            ui.label(egui::RichText::new(summary).weak());
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let (install_clicked, release_clicked) =
                                update_actions(ui, installing, "update_toast");
                            install |= install_clicked;
                            open_release_page |= release_clicked;
                        });
                        self.update_flow.installer.render_status(ui);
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

/// The shared "Install update" / "View release page" action row, drawn
/// identically in the toast and the Updates tab so the two never drift in
/// wording or in which platforms can install.
///
/// Returns `(install_clicked, release_page_clicked)`. `id_salt` distinguishes
/// the two call sites, which can be on screen at the same time.
pub(crate) fn update_actions(ui: &mut egui::Ui, installing: bool, id_salt: &str) -> (bool, bool) {
    // One-click install is implemented on Windows (#183) and macOS (#184). On
    // other platforms we still offer the manual path via the release page, so
    // the button is present but disabled with a reason.
    let supported = update_install::install_supported();
    // Salt the whole row, not just one button: the two call sites live in
    // different `Area`/`Window` namespaces today, so this is defensive rather
    // than load-bearing — but salting one button and not the other would read
    // as though the asymmetry meant something.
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
        install_btn.on_disabled_hover_text(
            "One-click install isn't available on this platform yet — use the release page",
        )
    };
    let release_clicked = ui
        .push_id(id_salt, |ui| ui.button("View release page"))
        .inner
        .clicked();
    (install_btn.clicked(), release_clicked)
}
