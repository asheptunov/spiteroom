//! The Send Feedback window, and the places that open it.

use egui::{Context, Response, RichText, TextEdit, Ui};

use super::report::{self, Kind, Limited, DESCRIPTION_BYTES, TITLE_BYTES};
use super::{FeedbackFlow, Phase};
use crate::{v2, RpeApp};

const OPEN: &str = "Send Feedback…";

fn menu_button(ui: &mut Ui) -> Response {
    ui.button(OPEN)
        .on_hover_text("Report a problem or share an idea")
}

/// The button on its own, for a settings row or footer.
pub(crate) fn button(flow: &mut FeedbackFlow, ui: &mut Ui) {
    if menu_button(ui).clicked() {
        flow.open();
    }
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
        ui.label("Feedback");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            button(flow, ui);
        });
    });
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
                Phase::Saved(_) => {
                    ui.label("Saved on this computer. Not sent yet.");
                    ui.label(
                        "Spiteroom will try again while it's open and each time it starts, \
                         for up to 30 days.",
                    );
                }
                Phase::Sent(receipt) => sent(ui, &receipt),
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
}

fn form(flow: &mut FeedbackFlow, ui: &mut Ui) {
    ui.horizontal(|ui| {
        for kind in Kind::ALL {
            ui.selectable_value(&mut flow.draft.kind, kind, kind.label());
        }
    });
    let kind = flow.draft.kind;
    let [title_full, description_full] = &mut flow.full;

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
    disclosure(flow, ui);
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
    ui.label(
        "Spiteroom's developer will receive only your title and description, whether it is a \
         problem or an idea, the time, a random report number and these details:",
    );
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
    ui.label("There is no contact field, so you won't get a reply.");
    ui.label("The report is deleted after 30 days. Backup copies expire later.");
}

fn sent(ui: &mut Ui, receipt: &str) {
    ui.label("Sent. Thank you.");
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
