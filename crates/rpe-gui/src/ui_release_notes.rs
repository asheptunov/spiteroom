//! The "What's new" area shown beside an update's install button (#433).
//!
//! Draws the blocks `rpe_update::notes` parsed. Nothing in it is a link.
//!
//! Tab reaches the area and the arrow, Page Up/Down, Home and End keys then
//! scroll it. Like arrows in a text field these belong to the focused widget,
//! so they are not in the keymap.

use eframe::egui;
use egui::accesskit::Role;
use egui::text::LayoutJob;
use egui::{Key, Modifiers, TextFormat, TextStyle};
use rpe_update::notes::{Block, Kind, Notes};

pub(crate) const TITLE: &str = "What’s new";
const CUT: &str = "View the release page to read the rest.";

/// `id_salt` separates the toast from the Updates tab. The area is as tall as
/// its text up to `max_height`, then scrolls.
pub(crate) fn show(ui: &mut egui::Ui, notes: &Notes, id_salt: &str, max_height: f32) {
    ui.label(egui::RichText::new(TITLE).strong());
    let id = egui::Id::new(("release notes", id_salt));
    let focused = ui.memory(|m| m.has_focus(id));
    let out = egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            crate::v2::scroll_inset(ui);
            if focused {
                scroll_keys(ui, max_height);
            }
            for (i, block) in notes.blocks.iter().enumerate() {
                if i > 0 && block.kind == Kind::Heading {
                    ui.add_space(6.0);
                }
                draw(ui, block);
            }
            if notes.truncated {
                ui.label(egui::RichText::new(CUT).weak());
            }
        });
    let area = ui.interact(out.inner_rect, id, egui::Sense::focusable_noninteractive());
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(Role::Document);
        node.set_label(TITLE);
        node.set_value(spoken(notes));
    });
    if area.has_focus() {
        let filter = egui::EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        // New UI draws one ring around whatever has focus.
        if !crate::v2::enabled(ui.ctx()) {
            ui.painter().rect_stroke(
                out.inner_rect,
                2.0,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Outside,
            );
        }
    }
}

fn scroll_keys(ui: &mut egui::Ui, view: f32) {
    const FAR: f32 = 1.0e6;
    let line = 40.0;
    let page = (view - line).max(line);
    let delta: f32 = ui.input_mut(|i| {
        [
            (Key::ArrowUp, line),
            (Key::ArrowDown, -line),
            (Key::PageUp, page),
            (Key::PageDown, -page),
            (Key::Home, FAR),
            (Key::End, -FAR),
        ]
        .into_iter()
        .map(|(key, by)| by * i.count_and_consume_key(Modifiers::NONE, key) as f32)
        .sum()
    });
    if delta != 0.0 {
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, delta),
            egui::style::ScrollAnimation::none(),
        );
    }
}

fn spoken(notes: &Notes) -> String {
    let mut text: Vec<String> = notes.blocks.iter().map(Block::text).collect();
    if notes.truncated {
        text.push(CUT.to_owned());
    }
    text.join("\n")
}

fn draw(ui: &mut egui::Ui, block: &Block) {
    let job = layout(ui, block);
    let label = egui::Label::new(job).wrap();
    match block.kind {
        Kind::Heading => {
            let heading = ui.add(label);
            ui.ctx().accesskit_node_builder(heading.id, |node| {
                node.set_role(Role::Heading);
                node.set_label(block.text());
            });
        }
        Kind::Bullet(depth) => {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(f32::from(depth) * 12.0);
                let row = ui.text_style_height(&TextStyle::Body);
                let (dot, _) = ui.allocate_exact_size(egui::vec2(12.0, row), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot.center(), 2.0, ui.visuals().text_color());
                ui.add(label);
            });
        }
        Kind::Paragraph | Kind::Code => {
            ui.add(label);
        }
    }
}

fn layout(ui: &egui::Ui, block: &Block) -> LayoutJob {
    let body = TextStyle::Body.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let visuals = ui.visuals();
    let mut job = LayoutJob::default();
    for span in &block.spans {
        let strong = span.bold || block.kind == Kind::Heading;
        let mut format = TextFormat {
            font_id: if span.code { &mono } else { &body }.clone(),
            color: if strong {
                visuals.strong_text_color()
            } else {
                visuals.text_color()
            },
            ..Default::default()
        };
        if span.code {
            format.background = visuals.code_bg_color;
        }
        job.append(&span.text, 0.0, format);
    }
    job
}

#[cfg(test)]
#[path = "ui_release_notes_tests.rs"]
mod tests;
