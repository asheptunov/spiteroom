//! Import toggles individual files, with the gallery's range and sweep gestures.
use super::{import_cell, ImportOverlay, ThumbStore};
use egui::{scroll_area::ScrollSource, Id, Modifiers, ScrollArea, Ui};
use rpe_catalog::ScanCandidate;
use std::sync::Arc;

type Row = (ScanCandidate, bool);

#[derive(Clone)]
struct Sweep {
    pressed: usize,
    start: usize,
    last: usize,
    value: bool,
    preserve: bool,
    initial: Arc<[bool]>,
    crossed: bool,
}

impl Sweep {
    fn new(rows: &[Row], anchor: Option<usize>, pressed: usize, mods: Modifiers) -> Self {
        let start = if mods.shift {
            anchor.unwrap_or(pressed)
        } else {
            pressed
        };
        let extend = mods.shift && start != pressed;
        let value = if extend {
            rows[start].1
        } else {
            !rows[pressed].1
        };
        Self {
            pressed,
            start,
            last: pressed,
            value,
            preserve: !value || mods.command,
            initial: rows.iter().map(|r| r.1).collect(),
            crossed: false,
        }
    }

    fn apply(&mut self, rows: &mut [Row], end: usize) {
        self.crossed |= end != self.pressed;
        self.last = end;
        let range = self.start.min(end)..=self.start.max(end);
        let single = !self.crossed && self.start == end;
        for (i, (photo, checked)) in rows.iter_mut().enumerate() {
            *checked = !photo.already_imported
                && if range.contains(&i) {
                    self.value
                } else {
                    (single || self.preserve) && self.initial[i]
                };
        }
    }
}

#[derive(Default, Clone)]
struct Selection {
    anchor: Option<usize>,
    sweep: Option<Sweep>,
}

fn key() -> Id {
    Id::new("import checkbox gestures")
}

pub(super) fn reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Selection>(key()));
}

pub(super) fn grid(ui: &mut Ui, ov: &mut ImportOverlay, thumbs: &mut ThumbStore) {
    let (touch, pressed, down, released, mods) = ui.input(|i| {
        (
            i.any_touches(),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.primary_released(),
            i.modifiers,
        )
    });
    let mut state = ui
        .data(|d| d.get_temp::<Selection>(key()))
        .unwrap_or_default();
    if state.anchor.is_some_and(|a| a >= ov.rows.len())
        || state
            .sweep
            .as_ref()
            .is_some_and(|s| s.initial.len() != ov.rows.len())
    {
        state = Selection::default();
    }
    if pressed || (!down && !released) || touch {
        state.sweep = None;
    }
    let mut hit = None;
    let mut clicked = None;
    // Match the platform's gallery selection conventions. Finger drags scroll.
    ScrollArea::vertical()
        .scroll_source(ScrollSource {
            drag: touch,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, (cand, checked)) in ov.rows.iter().enumerate() {
                    let response = import_cell(ui, thumbs, cand, *checked);
                    if cand.already_imported {
                        continue;
                    }
                    if pressed && !touch && response.is_pointer_button_down_on() {
                        state.sweep = Some(Sweep::new(&ov.rows, state.anchor, i, mods));
                    }
                    if response.clicked() {
                        clicked = Some(i);
                    }
                    if (down || released) && ui.rect_contains_pointer(response.interact_rect) {
                        hit = Some(i);
                    }
                }
            });
        });
    if let Some(s) = &mut state.sweep {
        if let Some(i) = hit {
            if i != s.last || (released && !s.crossed) {
                s.apply(&mut ov.rows, i);
                state.anchor = Some(s.start);
                ui.ctx().request_repaint();
            }
        }
    } else if let Some(i) = clicked {
        // Keyboard activation, touch tap, or a press and release in one frame.
        let mut s = Sweep::new(&ov.rows, state.anchor, i, mods);
        s.apply(&mut ov.rows, i);
        state.anchor = Some(s.start);
        ui.ctx().request_repaint();
    }
    if released {
        state.sweep = None;
    }
    ui.data_mut(|d| d.insert_temp(key(), state));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_drag_then_group_check_and_confirm_exit() {
        use crate::{smoke_helpers::*, v2, Catalog, RpeApp};
        use egui_kittest::{kittest::Queryable, Harness};
        let src = import_source();
        let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
        let ov = scanned_overlay(&mut app, src.path());
        app.import_flow.overlay = Some(ov);
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if !v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), true);
                }
                app.import_overlay_ui(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(1060., 670.));
        h.run_steps(10);
        settle_thumbs(&mut h);
        let a = h.get_by_label("Highlight a.arw").rect().center();
        let b = h.get_by_label("Highlight b.arw").rect().center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.input_mut()
            .events
            .extend([egui::Event::PointerMoved(a), button(a, true)]);
        h.step();
        h.input_mut().events.push(egui::Event::PointerMoved(b));
        h.step();
        h.input_mut().events.push(button(b, false));
        h.run_steps(3);
        assert!(h
            .state()
            .import_flow
            .overlay
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .all(|r| r.1));
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "b.arw")
            .click();
        h.run_steps(3);
        let rows = &h.state().import_flow.overlay.as_ref().unwrap().rows;
        assert!(!rows[0].1 && !rows[1].1);
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.query_by_label("Cancel import").is_none());
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "b.arw")
            .click();
        h.run_steps(3);
        let rows = &h.state().import_flow.overlay.as_ref().unwrap().rows;
        assert!(!rows[0].1 && rows[1].1);
        h.key_press(egui::Key::Escape);
        h.run_steps(6);
        h.get_by_label("Stay in Import").click();
        h.run_steps(5);
        h.get_by_label("Back").click();
        h.run_steps(6);
        h.get_by_label("Cancel import").click();
        h.run_steps(3);
        assert!(h.state().import_flow.overlay.is_none());
    }

    #[test]
    fn sweep_reverses_skips_duplicates_and_respects_modifiers() {
        let mut rows: Vec<Row> = (0..6)
            .map(|i| {
                (
                    ScanCandidate {
                        path: format!("{i}.arw").into(),
                        file_size: 1,
                        already_imported: i == 3,
                    },
                    i == 0,
                )
            })
            .collect();
        let values = |r: &[Row]| r.iter().map(|row| row.1).collect::<Vec<_>>();
        let mut sweep = Sweep::new(&rows, None, 2, Modifiers::COMMAND);
        sweep.apply(&mut rows, 5);
        assert_eq!(values(&rows), [true, false, true, false, true, true]);
        sweep.apply(&mut rows, 4);
        assert_eq!(values(&rows), [true, false, true, false, true, false]);
        Sweep::new(&rows, Some(2), 5, Modifiers::SHIFT).apply(&mut rows, 5);
        assert_eq!(values(&rows), [false, false, true, false, true, true]);
        Sweep::new(&rows, None, 5, Modifiers::NONE).apply(&mut rows, 2);
        assert!(rows.iter().all(|row| !row.1));
    }
}
