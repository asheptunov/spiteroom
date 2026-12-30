//! The Send Feedback window, and the places that open it.

use egui::{Context, Response, RichText, Ui};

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

/// Settings leaves with the window while a screenshot is taken, and comes back
/// as it was. In the New UI it covers everything the picture is meant to show.
pub(crate) fn step_aside(app: &mut RpeApp) {
    let flow = &mut app.support_flow.feedback;
    if flow.images.hiding() {
        flow.aside = flow.aside.take().or_else(|| app.overlays.settings.take());
    } else if flow.aside.is_some() {
        app.overlays.settings = flow.aside.take();
    }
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
        ui.spacing_mut().scroll.floating_allocated_width = 0.;
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .min_scrolled_height(height)
            .max_height(height)
            .show(ui, |ui| {
                if v2::enabled(ui.ctx()) {
                    v2::scroll_inset(ui);
                }
                match flow.phase.clone() {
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
                        ui.label(concat!(
                            env!("RPE_BRAND_DISPLAY_NAME"),
                            " will keep trying for up to an hour."
                        ));
                    }
                    Phase::Saved(_) => {
                        ui.label("Saved on this computer. Not sent yet.");
                        ui.label(concat!(
                            env!("RPE_BRAND_DISPLAY_NAME"),
                            " will try again while it's open and each time it starts, \
                             for up to 30 days."
                        ));
                    }
                    Phase::Sent(receipt) => {
                        sent(ui, flow.draft.kind, flow.draft.contact, receipt.as_deref());
                        if let Some(news) = &flow.images.news {
                            ui.colored_label(ui.visuals().warn_fg_color, news);
                        }
                    }
                }
            });
        if let Some(news) = &flow.delivered {
            crate::v2::note(ui, news);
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
    } else if flow.phase == Phase::Editing {
        images_window::drop_files(&mut flow.images, ctx, modal.response.rect);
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
        .add(
            v2::field(ui, &mut title)
                .desired_width(f32::INFINITY)
                .hint_text(kind.title_hint()),
        )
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
    v2::scrollable_text_area(
        ui,
        "feedback description",
        6,
        160.,
        &mut description,
        |edit| edit.hint_text(kind.hint()),
    )
    .labelled_by(label.id);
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
        ui.horizontal(|ui| {
            let label = ui.label("Email");
            let mut email = Limited {
                text: &mut flow.draft.email,
                max: EMAIL_BYTES,
                full: email_full,
            };
            let width = ui.available_width().max(30.);
            ui.add(
                v2::field(ui, &mut email)
                    .desired_width(width)
                    .hint_text("name@example.com"),
            )
            .labelled_by(label.id);
        });
        room(
            ui,
            "email address",
            &flow.draft.email,
            EMAIL_BYTES,
            *email_full,
        );
    }
    if kind == Kind::Problem && flow.log.is_some() {
        v2::toggle(ui, &mut flow.draft.with_log, "Include the recent app log").on_hover_text(
            concat!(
                "The log lists what ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                " did, any errors and your graphics hardware. \
             It helps find the cause. Photo names, folder names, email addresses and your \
             user name are removed."
            ),
        );
    }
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
        crate::v2::note(
            ui,
            format!("The {field} is {}% full.", text.len() * 100 / max),
        );
    }
}

fn disclosure(flow: &FeedbackFlow, ui: &mut Ui) {
    let log = flow.log.as_deref().filter(|_| flow.draft.sends_log());
    ui.add_space(8.);
    v2::section(ui, "What gets shared", false, |ui| shared(flow, log, ui));
}

fn shared(flow: &FeedbackFlow, log: Option<&str>, ui: &mut Ui) {
    let build = flow.config.as_ref().map_or("", |c| c.build_sha.as_str());
    let images = match flow.images.pictures.len() {
        0 => "",
        _ => " your images,",
    };
    ui.label(format!(
        "{}'s developer receives what you enter above,{images} the time, a random \
         report number and these details:",
        crate::branding::APP_NAME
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
    if let Some(mut text) = log {
        let label = ui.label("App log");
        v2::scrollable_text_area(ui, "feedback log", 8, 160., &mut text, |edit| {
            edit.font(egui::TextStyle::Monospace)
        })
        .labelled_by(label.id);
        ui.label(
            "Photo names, folder names, email addresses and your user name are removed \
             from the log.",
        );
    }
    ui.label("The report is deleted after 30 days. Backup copies expire later.");
}

fn sent(ui: &mut Ui, kind: Kind, contact: bool, receipt: Option<&str>) {
    ui.add(egui::Label::new(kind.received()).wrap());
    if contact {
        ui.add(egui::Label::new("The developer team may reach out if they have questions.").wrap());
    }
    let Some(receipt) = receipt else { return };
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        ui.weak("Receipt ID");
        ui.add(egui::Label::new(RichText::new(receipt).monospace()).wrap());
        if v2::icon(ui, "Copy receipt ID", "copy").clicked() {
            ui.ctx().copy_text(receipt.to_owned());
        }
    });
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
                crate::v2::note(ui, reason);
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
