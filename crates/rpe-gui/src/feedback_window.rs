//! The Send Feedback window, and the places that open it.

use egui::{Context, Response, RichText, TextEdit, Ui};

use super::report::{self, Kind, Limited, DESCRIPTION_BYTES, EMAIL_BYTES, TITLE_BYTES};
use super::{images_window, FeedbackFlow, Phase};
use crate::{v2, RpeApp};

const OPEN: &str = "Send Feedback…";

fn menu_button(ui: &mut Ui) -> Response {
    ui.button(OPEN)
        .on_hover_text("Report a problem or make a suggestion")
}

pub(crate) fn menu_item(app: &mut RpeApp, ui: &mut Ui) {
    if menu_button(ui).clicked() {
        app.support_flow.feedback.open();
        if v2::enabled(ui.ctx()) {
            crate::v2_glass::close(ui.ctx());
        }
        ui.close();
    }
}

/// The Classic UI File menu's support group.
pub(crate) fn classic_menu_items(app: &mut RpeApp, ui: &mut Ui) {
    menu_item(app, ui);
    if ui
        .button("Export Diagnostic Bundle…")
        .on_hover_text("Review and save privacy-redacted support diagnostics")
        .clicked()
    {
        app.open_diagnostics_overlay();
        ui.close();
    }
}

pub(crate) fn settings_row(flow: &mut FeedbackFlow, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Problems and suggestions");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if menu_button(ui).clicked() {
                flow.open();
            }
        });
    });
}

/// Stands in for the window while a screenshot is taken. It draws nothing, and
/// keeps the app behind it from taking clicks and keys.
pub(super) fn hidden(ctx: &Context) {
    egui::Modal::new(egui::Id::new("feedback screenshot"))
        .backdrop_color(egui::Color32::TRANSPARENT)
        .frame(egui::Frame::NONE)
        .show(ctx, |_| {});
}

pub(super) fn show(flow: &mut FeedbackFlow, ctx: &Context) {
    let mut close = false;
    let bounds = ctx.content_rect();
    let modal = v2::utility_dialog(ctx, "send feedback").show(ctx, |ui| {
        ui.set_width((bounds.width() - 70.).clamp(225., 500.));
        ui.horizontal(|ui| {
            ui.heading("Send Feedback");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = v2::icon(ui, "Close feedback", "close").clicked();
            });
        });
        // Both bounds, or the window grows a few points a frame after a
        // shorter view and its buttons move under the pointer.
        let height = (bounds.height() - 190.).max(80.);
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .min_scrolled_height(height)
            .max_height(height)
            .show(ui, |ui| match flow.phase.clone() {
                Phase::Editing => form(flow, ui),
                Phase::Sending(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Sending…");
                    });
                    ui.label("You can close this window.");
                }
                Phase::Saved(_) if flow.images.text_arrived => {
                    ui.label("Your report was sent. Some images haven't been sent yet.");
                    ui.label("Spiteroom will keep trying for up to an hour.");
                }
                Phase::Saved(_) => {
                    ui.label("Saved on this computer. Not sent yet.");
                    ui.label(
                        "Spiteroom will try again while it's open and each time it starts, \
                         for up to 30 days.",
                    );
                }
                Phase::Sent(receipt) => {
                    sent(ui, receipt.as_deref());
                    if let Some(news) = &flow.images.news {
                        ui.label(news);
                    }
                }
            });
        if let Some(news) = &flow.delivered {
            ui.weak(news);
        }
        if let Some(notice) = &flow.notice {
            ui.colored_label(ui.visuals().warn_fg_color, notice);
        }
        ui.add_space(6.);
        close |= footer(flow, ui);
    });
    // A click outside leaves the window open: the second half of a double-click
    // on Send lands there once the window has shrunk.
    if close || (!modal.backdrop_response.clicked() && modal.should_close()) {
        flow.close();
    }
    images_window::enlarged(&mut flow.images, ctx);
}

fn form(flow: &mut FeedbackFlow, ui: &mut Ui) {
    ui.horizontal(|ui| {
        for kind in Kind::ALL {
            ui.selectable_value(&mut flow.draft.kind, kind, kind.label());
        }
    });
    let kind = flow.draft.kind;
    let [title_full, description_full, email_full] = &mut flow.full;

    let label = ui.label("Title");
    let mut title = Limited {
        text: &mut flow.draft.title,
        max: TITLE_BYTES,
        full: title_full,
    };
    let field = ui
        .add(TextEdit::singleline(&mut title).desired_width(f32::INFINITY))
        .labelled_by(label.id);
    if std::mem::take(&mut flow.focus) {
        field.request_focus();
    }
    room(ui, "title", &flow.draft.title, TITLE_BYTES, *title_full);

    let label = ui.label("Description");
    let mut description = Limited {
        text: &mut flow.draft.description,
        max: DESCRIPTION_BYTES,
        full: description_full,
    };
    egui::ScrollArea::vertical()
        .id_salt("feedback description")
        .max_height(160.)
        .show(ui, |ui| {
            ui.add(
                TextEdit::multiline(&mut description)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .hint_text(kind.hint()),
            )
            .labelled_by(label.id);
        });
    room(
        ui,
        "description",
        &flow.draft.description,
        DESCRIPTION_BYTES,
        *description_full,
    );

    images_window::section(&mut flow.images, ui);

    ui.add_space(8.);
    v2::toggle(
        ui,
        &mut flow.draft.contact,
        "Allow contacting me about this",
    )
    .on_hover_text("Share an email address for questions about this report.");
    if flow.draft.contact {
        let label = ui.label("Email");
        let mut email = Limited {
            text: &mut flow.draft.email,
            max: EMAIL_BYTES,
            full: email_full,
        };
        ui.add(TextEdit::singleline(&mut email).desired_width(f32::INFINITY))
            .labelled_by(label.id);
        room(
            ui,
            "email address",
            &flow.draft.email,
            EMAIL_BYTES,
            *email_full,
        );
    }
    if kind == Kind::Problem {
        if let Some(log) = &flow.log {
            app_log(ui, &mut flow.draft.with_log, &mut flow.log_shown, log);
        }
    }
    disclosure(flow, ui);
}

fn app_log(ui: &mut Ui, include: &mut bool, shown: &mut bool, log: &str) {
    v2::toggle(ui, include, "Include the recent app log").on_hover_text(
        "The log lists what Spiteroom did, any errors and your graphics hardware. \
         It helps find the cause.",
    );
    if !*include {
        return;
    }
    ui.weak(
        "Photo names, folder names, email addresses and your user name are removed from the log.",
    );
    let label = if *shown { "Hide log" } else { "Show log" };
    if ui.button(label).clicked() {
        *shown = !*shown;
    }
    if *shown {
        let label = ui.label("App log");
        egui::ScrollArea::vertical()
            .id_salt("feedback log")
            .max_height(160.)
            .show(ui, |ui| {
                let mut text = log;
                ui.add(
                    TextEdit::multiline(&mut text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            });
    }
}

/// Say how much room is left once it starts to matter.
fn room(ui: &mut Ui, field: &str, text: &str, max: usize, left_out: bool) {
    if left_out {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!("The {field} is full. Some text didn't fit."),
        );
    } else if text.len() * 5 >= max * 4 {
        ui.weak(format!("The {field} is {}% full.", text.len() * 100 / max));
    }
}

fn disclosure(flow: &FeedbackFlow, ui: &mut Ui) {
    let build = flow.config.as_ref().map_or("", |c| c.build_sha.as_str());
    ui.add_space(8.);
    ui.label(RichText::new("What gets shared").strong());
    let log = flow.draft.sends_log() && flow.log.is_some();
    ui.label(format!(
        "Spiteroom's developer will receive what you enter above, {}{}the time, a random \
         report number and these details:",
        if flow.images.pictures.is_empty() {
            ""
        } else {
            "your images, "
        },
        if log { "the app log, " } else { "" }
    ));
    egui::Grid::new("feedback details")
        .num_columns(2)
        .spacing([16., 4.])
        .show(ui, |ui| {
            for (name, value) in [
                ("App version", env!("CARGO_PKG_VERSION")),
                ("Build", build),
                ("System", report::system()),
                ("Processor", report::processor()),
            ] {
                ui.label(name);
                ui.add(egui::Label::new(value).wrap());
                ui.end_row();
            }
        });
    if flow.images.shown() {
        let too = if flow.images.pictures.is_empty() {
            "Images you add are sent too. "
        } else {
            ""
        };
        ui.label(format!("{too}A screenshot can show photos and names."));
    }
    ui.label("The report is deleted after 30 days. Backup copies expire later.");
}

fn sent(ui: &mut Ui, receipt: Option<&str>) {
    ui.label("Sent. Thank you.");
    let Some(receipt) = receipt else { return };
    ui.label("Receipt ID");
    ui.add(egui::Label::new(RichText::new(receipt).monospace()).wrap());
    if ui.button("Copy receipt ID").clicked() {
        ui.ctx().copy_text(receipt.to_owned());
    }
}

/// The fixed row under the body. Returns whether to close.
fn footer(flow: &mut FeedbackFlow, ui: &mut Ui) -> bool {
    let mut close = false;
    let mut send = false;
    let mut again = false;
    ui.horizontal_wrapped(|ui| match flow.phase {
        Phase::Editing => {
            let blocker = flow.blocker();
            send = ui
                .add_enabled(blocker.is_none(), egui::Button::new("Send"))
                .clicked();
            close = ui.button("Close").clicked();
            if let Some(reason) = blocker {
                ui.weak(reason);
            }
        }
        Phase::Sending(_) => close = ui.button("Close").clicked(),
        Phase::Saved(_) | Phase::Sent(_) => {
            close = ui.button("Close").clicked();
            again = ui.button("Write More Feedback").clicked();
        }
    });
    if send {
        flow.send();
        ui.ctx().request_repaint();
    }
    if again {
        flow.start_over();
        ui.ctx().request_repaint();
    }
    close
}
