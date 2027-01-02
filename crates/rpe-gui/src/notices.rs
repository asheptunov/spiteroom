//! The status message as a card in New UI, and in the log for both interfaces.
//!
//! A problem stays until it is dismissed or something newer replaces it.

use std::path::PathBuf;

use egui::{accesskit::Live, Align2, Context, Id, LayerId, Order};

use crate::{logging, v2, RpeApp};

const AREA: &str = "status message";
pub(crate) const DEVELOP_SAVED: &str = "Develop edit saved.";

pub(crate) fn develop_saved(ui: &mut egui::Ui, status: &str) {
    if status == DEVELOP_SAVED {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(16., 16.), egui::Sense::hover());
        let center = rect.center();
        let stroke = egui::Stroke::new(1.5, ui.visuals().weak_text_color());
        ui.painter().add(egui::Shape::line(
            vec![
                center + egui::vec2(-4., 0.),
                center + egui::vec2(-1., 3.),
                center + egui::vec2(5., -3.),
            ],
            stroke,
        ));
        let response = response.on_hover_text(DEVELOP_SAVED);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, DEVELOP_SAVED)
        });
    }
}

#[derive(Default)]
pub struct Notices {
    /// The status when the last frame ended. `None` before the first frame.
    last: Option<String>,
    card: Option<Card>,
}

struct Card {
    problem: bool,
    reveal: Option<Reveal>,
    /// When it goes away by itself.
    until: f64,
}

enum Reveal {
    File(PathBuf),
    Folder(PathBuf),
}

impl Reveal {
    fn for_exports(files: &[PathBuf]) -> Option<Self> {
        let first = files.first()?;
        if files.len() == 1 {
            return first.is_file().then(|| Self::File(first.clone()));
        }
        let folder = first.parent()?;
        (folder.is_dir() && files.iter().all(|file| file.parent() == Some(folder)))
            .then(|| Self::Folder(folder.to_owned()))
    }

    fn open(&self) -> Result<(), String> {
        match self {
            Self::File(path) => crate::platform::reveal_path(path),
            Self::Folder(folder) if folder.is_dir() => {
                open::that(folder).map_err(|e| format!("Could not open the export folder. {e}"))
            }
            Self::Folder(_) => Err("Could not find the export folder.".into()),
        }
    }
}

fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(windows) {
        "Show in File Explorer"
    } else {
        "Show in File Browser"
    }
}

pub(crate) fn export_finished(
    app: &mut RpeApp,
    ctx: &Context,
    outcome: &crate::export::ExportOutcome,
) {
    app.status = outcome.summary();
    // Two exports of the same size are separate completions.
    app.overlays.notices.last = Some(String::new());
    track(app, ctx);
    if let Some(card) = &mut app.overlays.notices.card {
        card.reveal = Reveal::for_exports(&outcome.exported);
    }
}

/// Most messages are text by the time they get here, so go by the wording that
/// the app uses for problems.
pub(crate) fn is_problem(message: &str) -> bool {
    if message == crate::session_exit::NOTICE {
        return true;
    }
    let message = message.to_lowercase().replace('\u{2019}', "'");
    let signs = [
        "could not",
        "couldn't",
        "can't",
        "failed",
        "not usable",
        "skipped",
    ];
    signs.iter().any(|sign| message.contains(sign))
}

/// Notice a message set during this frame. Returns whether there is one.
pub(crate) fn track(app: &mut RpeApp, ctx: &Context) -> bool {
    let notices = &mut app.overlays.notices;
    if notices.last.as_ref() == Some(&app.status) {
        return false;
    }
    let first = notices.last.replace(app.status.clone()).is_none();
    let problem = is_problem(&app.status);
    notices.card = None;
    if app.status.is_empty() {
        return true;
    }
    if app.status != crate::session_exit::NOTICE {
        logging::log(
            if problem {
                logging::Level::Warn
            } else {
                logging::Level::Info
            },
            &app.status,
        );
    }
    // The number of photos at startup is no news.
    if problem || (!first && app.status != DEVELOP_SAVED) {
        let reading = app.status.chars().count() as f64 / 15.;
        notices.card = Some(Card {
            problem,
            reveal: None,
            until: ctx.input(|i| i.time) + reading.max(6.),
        });
    }
    true
}

/// Below the bottom of the given cards, if they are on screen.
pub(crate) fn below(ctx: &Context, top: f32, cards: &[&str]) -> f32 {
    ctx.memory(|m| {
        let shown = |id: &&str| {
            [Order::Middle, Order::Foreground].into_iter().any(|order| {
                m.areas()
                    .visible_last_frame(&LayerId::new(order, Id::new(*id)))
            })
        };
        cards
            .iter()
            .filter(|id| shown(id))
            .filter_map(|id| m.area_rect(Id::new(*id)))
            .fold(top, |top, rect| top.max(rect.bottom() + 8.))
    })
}

pub(crate) fn show(app: &mut RpeApp, ctx: &Context) {
    let Some(card) = &mut app.overlays.notices.card else {
        return;
    };
    let now = ctx.input(|i| i.time);
    if !card.problem && now >= card.until {
        app.overlays.notices.card = None;
        return;
    }
    let top = below(ctx, 74., &["update_toast", "background work"]);
    let corner = if v2::enabled(ctx) {
        crate::v2_glass::notice_corner(ctx, top)
    } else {
        [-20., top]
    };
    let window = ctx.content_rect();
    let mut dismissed = false;
    let mut reveal = false;
    let area = egui::Area::new(Id::new(AREA))
        .anchor(Align2::RIGHT_TOP, corner)
        .order(Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(12)
                .corner_radius(v2::rounding(ctx, 16))
                .fill(v2::glass_color(ctx, 241))
                .show(ui, |ui| {
                    ui.set_width((window.width() - 70.).clamp(120., 360.));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        dismissed = v2::icon(ui, "Dismiss message", "close").clicked();
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            egui::ScrollArea::vertical()
                                .max_height((window.height() - top - 60.).max(40.))
                                .show(ui, |ui| {
                                    let text = ui.add(egui::Label::new(&app.status).wrap());
                                    ctx.accesskit_node_builder(text.id, |node| {
                                        node.set_live(Live::Polite);
                                    });
                                });
                        });
                    });
                    if card.reveal.is_some() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            reveal = crate::mouse_click::button(ui, reveal_label());
                        });
                    }
                });
        });
    if reveal {
        if let Some(Err(error)) = card.reveal.as_ref().map(Reveal::open) {
            app.status = error;
        }
    }
    if dismissed {
        app.overlays.notices.card = None;
        // The same problem again is news again.
        app.status.clear();
        app.overlays.notices.last = Some(String::new());
    } else if !card.problem {
        // Nothing goes away while someone is reading or selecting it.
        if area.response.contains_pointer() {
            card.until = card.until.max(now + 2.);
        }
        let left = std::time::Duration::from_secs_f64((card.until - now).max(0.));
        ctx.request_repaint_after(left);
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
