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
        }))
    }

    fn minimum(&self) -> Option<Version> {
        self.info
            .minimum
            .as_deref()
            .and_then(Version::parse_plain)
            .filter(|v| *v > Version::current())
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        self.content(ui, || {
            rpe_update::GitHubReleaseFeed::from_env("asheptunov", "spiteroom")
        })
    }

    fn content<F: ReleaseFeed + Send + 'static>(&mut self, ui: &mut Ui, feed: impl FnOnce() -> F) {
        ui.heading("This catalog needs a newer version of Spiteroom");
        if let Some(min) = self.minimum() {
            ui.label(format!(
                "Use Spiteroom {min} or later. You have {}.",
                Version::current()
            ));
        } else {
            ui.label(format!(
                "This catalog uses format {}. Spiteroom {} supports formats through {}.",
                self.info.schema,
                Version::current(),
                rpe_catalog::MAX_READABLE_SCHEMA
            ));
        }
        ui.weak(build_label());
        if self.info.kind.as_deref() == Some("development") {
            ui.label("A development build last saved this catalog. Its format may not be available in a public release yet.");
        }
        if let Some(writer) = &self.info.writer {
            let sha = self
                .info
                .commit
                .as_deref()
                .and_then(|s| s.get(..7))
                .map(|s| format!(" · {s}"))
                .unwrap_or_default();
            ui.weak(format!("Last saved with Spiteroom {writer}{sha}"));
        }
        ui.label("Your catalog hasn’t been changed.");
        if let Some(result) = self.checker.poll() {
            self.result = Some(result);
        }
        ui.add_space(6.);
        if self.checker.is_busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking for updates…");
            });
        } else if ui.button("Check for updates").clicked() {
            self.result = None;
            self.error = None;
            self.checker
                .start(ui.ctx(), feed(), rpe_update::Channel::Stable);
        }
        match &self.result {
            Some(UpdateCheckOutcome::Available { version, release }) => {
                if self.minimum().is_some_and(|floor| *version < floor) {
                    ui.label(format!(
                        "The latest release, {version}, is still too old for this catalog."
                    ));
                } else {
                    if self.minimum().is_some() {
                        ui.label(format!("Spiteroom {version} supports this catalog format."));
                    } else {
                        ui.label(format!("Spiteroom {version} is available. Check the release notes for support for format {}.",self.info.schema));
                    }
                    if ui.button("View release").clicked() {
                        self.error = platform::open_url(&release.html_url).err();
                    }
                }
            }
            Some(UpdateCheckOutcome::UpToDate) => {
                ui.label("No newer public release was found. Try the build that last saved this catalog.");
            }
            Some(UpdateCheckOutcome::Failed(_)) => {
                ui.label("Couldn’t check for updates. Check your connection and try again.");
            }
            None => {}
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
    }
}

pub(crate) fn modal(ctx: &Context, slot: &mut Option<Box<Notice>>) {
    let Some(notice) = slot.as_mut() else { return };
    let mut close = false;
    let response = egui::Modal::new(egui::Id::new("catalog upgrade")).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 70.).clamp(180., 460.));
        ui.horizontal(|ui| {
            ui.strong("Open catalog");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = crate::v2::icon(ui, "Close", "close").clicked();
            });
        });
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 146.).max(110.))
            .show(ui, |ui| notice.show(ui));
        close |= ui.button("Keep current catalog").clicked();
    });
    if close || response.should_close() {
        *slot = None;
    }
}

#[cfg(test)]
#[path = "catalog_upgrade_tests.rs"]
mod tests;
