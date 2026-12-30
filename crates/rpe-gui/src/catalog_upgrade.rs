//! Shared by startup recovery and the catalog switch dialog in both interfaces.
use crate::{
    platform,
    update_check::{UpdateCheckOutcome, UpdateChecker},
};
use egui::{Context, Ui};
use rpe_catalog::compatibility::{self, Requirement};
use rpe_update::{ReleaseFeed, Version};
use std::path::Path;

pub(crate) struct Notice {
    info: Requirement,
    checker: UpdateChecker,
    result: Option<UpdateCheckOutcome>,
    error: Option<String>,
    /// Test endpoint; None asks the public release feed.
    pub(crate) feed_base_url: Option<String>,
}

pub(crate) fn build_label() -> String {
    let kind = if compatibility::KIND == "official" {
        "Official release"
    } else {
        "Development build"
    };
    let sha = compatibility::COMMIT;
    format!("{kind} · {}", sha.get(..10).unwrap_or(sha))
}

impl Notice {
    pub(crate) fn inspect(path: &Path) -> Option<Box<Self>> {
        let info = compatibility::newer(path)?;
        Some(Box::new(Self {
            info,
            checker: UpdateChecker::default(),
            result: None,
            error: None,
            feed_base_url: None,
        }))
    }

    fn minimum(&self) -> Option<Version> {
        self.info
            .minimum
            .as_deref()
            .and_then(Version::parse_plain)
            .filter(|v| *v > Version::current())
    }

    fn message(&self) -> String {
        if let Some(min) = self.minimum() {
            let app = crate::branding::APP_NAME;
            return format!(
                "This catalog requires {app} {min} or later. You’re using {}. Update {app} to open it.",
                Version::current()
            );
        }
        if self.info.kind.as_deref() == Some("development") {
            let build = self
                .info
                .commit
                .as_deref()
                .and_then(|s| s.get(..7))
                .map(|sha| format!("development build {sha}"))
                .unwrap_or_else(|| "a development build".to_owned());
            return format!("This catalog was saved with {build}. Open it with that build or a newer one. If you don’t have access, contact the catalog owner.");
        }
        format!(
            "This catalog requires a newer version of {}. You’re using {}.",
            crate::branding::APP_NAME,
            Version::current()
        )
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, startup: bool) -> bool {
        let base = self.feed_base_url.clone();
        self.content(ui, startup, || match base {
            Some(url) => rpe_update::GitHubReleaseFeed::new(
                url,
                rpe_core::brand::GITHUB_OWNER,
                rpe_core::brand::GITHUB_REPO,
            ),
            None => rpe_update::GitHubReleaseFeed::from_env(
                rpe_core::brand::GITHUB_OWNER,
                rpe_core::brand::GITHUB_REPO,
            ),
        })
    }

    fn content<F: ReleaseFeed + Send + 'static>(
        &mut self,
        ui: &mut Ui,
        startup: bool,
        feed: impl FnOnce() -> F,
    ) -> bool {
        ui.label(self.message());
        if let Some(result) = self.checker.poll() {
            self.result = Some(result);
        }
        let mut cancel = false;
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if self.checker.is_busy() {
                ui.spinner();
                ui.label("Checking for updates…");
            } else if ui.button("Check for updates").clicked() {
                self.result = None;
                self.error = None;
                self.checker
                    .start(ui.ctx(), feed(), rpe_update::Channel::Stable);
            }
            if !startup {
                cancel = ui.button("Cancel").clicked();
            }
        });
        match &self.result {
            Some(UpdateCheckOutcome::Available { version, release }) => {
                if self.minimum().is_some_and(|floor| *version < floor) {
                    ui.label(format!(
                        "The latest release, {version}, is still too old for this catalog."
                    ));
                } else {
                    if self.minimum().is_some() {
                        ui.label(format!(
                            "{} {version} supports this catalog format.",
                            crate::branding::APP_NAME
                        ));
                    } else {
                        ui.label(format!(
                            "{} {version} is available. Check the release notes for compatibility.",
                            crate::branding::APP_NAME
                        ));
                    }
                    if ui.button("View release").clicked() {
                        self.error = platform::open_url(&release.html_url).err();
                    }
                }
            }
            Some(UpdateCheckOutcome::UpToDate) => {
                ui.label("No newer public release was found. Try the application version that this catalog was last saved with.");
            }
            Some(UpdateCheckOutcome::Failed(_)) => {
                ui.label("Couldn’t check for updates. Check your connection and try again.");
            }
            None => {}
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
        cancel
    }
}

pub(crate) const TITLE: &str = "Can’t open catalog";

/// Same surface on startup and when another catalog is already open.
pub(crate) fn dialog(ctx: &Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let gallery = crate::v2::enabled(ctx);
    let mut frame = egui::Frame::window(&ctx.global_style()).inner_margin(20);
    if gallery {
        frame = frame
            .corner_radius(22)
            .fill(crate::v2::glass_color(ctx, 247));
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new(("catalog recovery", title)))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(88))
        .show(ctx, |ui| {
            let bounds = ctx.content_rect();
            ui.set_width((bounds.width() - 70.).clamp(160., 420.));
            ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
            ui.spacing_mut().interact_size.y = 32.;
            ui.horizontal(|ui| {
                ui.heading(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = crate::v2::icon(ui, "Close", "close").clicked();
                });
            });
            egui::ScrollArea::vertical()
                .max_height((bounds.height() - 118.).max(64.))
                .auto_shrink([false, true])
                .show(ui, body);
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| gallery) {
        let mut shapes = Vec::new();
        crate::v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    close || modal.should_close()
}

pub(crate) fn modal(ctx: &Context, slot: &mut Option<Box<Notice>>) {
    let Some(notice) = slot.as_mut() else { return };
    let mut cancel = false;
    let close = dialog(ctx, TITLE, |ui| cancel = notice.show(ui, false));
    if close || cancel {
        *slot = None;
    }
}

#[cfg(test)]
#[path = "catalog_upgrade_tests.rs"]
mod tests;
