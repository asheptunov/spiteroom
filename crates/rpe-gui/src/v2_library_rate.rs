//! One compact row. Names and selected states remain available to assistive
//! technology even where the visual affordance is just a star or a swatch.
use super::*;
use egui::{vec2, Color32, Rect, Shape, Stroke, Ui};

// Preserve slot geometry while the selected background follows the value.
// Store offsets from the group origin so opening or moving the glass panel
// never leaves an animation behind in screen coordinates.
struct Track {
    bg: egui::layers::ShapeIdx,
    bounds: Rect,
    active: Option<Rect>,
}

impl Track {
    fn start(ui: &Ui) -> Self {
        Self {
            bg: ui.painter().add(Shape::Noop),
            bounds: Rect::NOTHING,
            active: None,
        }
    }

    fn finish(self, ui: &Ui, name: &str) {
        let id = ui.id().with(name);
        let duration = if crate::v2::motion(ui.ctx()) {
            0.155
        } else {
            0.
        };
        let tint = ui.visuals().text_color();
        let mut shapes = vec![Shape::rect_filled(
            self.bounds,
            18,
            tint.gamma_multiply(0.06),
        )];
        let opacity =
            ui.ctx()
                .animate_bool_with_time(id.with("on"), self.active.is_some(), duration);
        let [offset, width] = ui.data_mut(|d| {
            let last = d.get_temp_mut_or_default::<[f32; 2]>(id.with("last"));
            if let Some(rect) = self.active {
                *last = [rect.left() - self.bounds.left(), rect.width()];
            }
            *last
        });
        let x = ui
            .ctx()
            .animate_value_with_time(id.with("offset"), offset, duration);
        if opacity > 0. && width > 0. {
            let pill = Rect::from_min_size(
                self.bounds.min + vec2(x, 0.),
                vec2(width, self.bounds.height()),
            )
            .shrink(1.);
            shapes.push(Shape::rect_filled(
                pill,
                18,
                tint.gamma_multiply(0.19 * opacity),
            ));
            shapes.push(Shape::rect_stroke(
                pill,
                18,
                (1., tint.gamma_multiply(0.21 * opacity)),
                egui::StrokeKind::Inside,
            ));
        }
        ui.painter().set(self.bg, Shape::Vec(shapes));
    }
}

fn control(
    ui: &mut Ui,
    width: f32,
    name: &str,
    on: bool,
    track: &mut Track,
    draw: impl FnOnce(&egui::Painter, Rect, Color32),
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.), egui::Sense::click());
    track.bounds = track.bounds.union(rect);
    if on {
        track.active = Some(rect);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), on, name)
    });
    let color = if on || response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let duration = if crate::v2::motion(ui.ctx()) {
        0.12
    } else {
        0.
    };
    let amount = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.has_focus() || response.hovered(),
        duration,
    );
    if amount > 0. {
        ui.painter()
            .rect_filled(rect, 18, color.gamma_multiply(0.11 * amount));
        if response.has_focus() {
            ui.painter()
                .rect_stroke(rect, 18, (1., color), egui::StrokeKind::Inside);
        }
    }
    draw(ui.painter(), rect, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(name)
        .clicked()
}

fn star(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let center = r.center();
    if !filled {
        p.circle_filled(center, 2.7, c);
        return;
    }
    let points: Vec<_> = (0..10)
        .map(|i| {
            let angle = (i as f32 * 0.2 - 0.5) * std::f32::consts::PI;
            center + egui::Vec2::angled(angle) * if i % 2 == 0 { 9.5 } else { 4.6 }
        })
        .collect();
    for i in (0..10).step_by(2) {
        p.add(Shape::convex_polygon(
            vec![
                points[(i + 9) % 10],
                points[i],
                points[(i + 1) % 10],
                center,
            ],
            c,
            Stroke::NONE,
        ));
    }
}

fn flags(
    ui: &mut Ui,
    width: f32,
    current: Option<Flag>,
    action: &mut Option<Action>,
    filter: bool,
) {
    let mut track = Track::start(ui);
    for (flag, label) in [
        (Flag::Pick, "Pick"),
        (Flag::Reject, "Reject"),
        (Flag::Unflagged, "Unflag"),
    ] {
        let label = if filter {
            match flag {
                Flag::Pick => "Picked",
                Flag::Reject => "Rejected",
                Flag::Unflagged => "Unflagged",
            }
        } else {
            label
        };
        let on = current == Some(flag);
        if control(ui, width, label, on, &mut track, |p, r, c| {
            let center = r.center();

            let stroke = (1.9, c);
            match flag {
                Flag::Pick => {
                    p.add(Shape::line(
                        vec![
                            center + vec2(-6., 0.),
                            center + vec2(-2., 4.),
                            center + vec2(6., -5.),
                        ],
                        stroke,
                    ));
                }
                Flag::Reject => {
                    for d in [-5., 5.] {
                        p.line_segment([center - vec2(d, 5.), center + vec2(d, 5.)], stroke);
                    }
                }
                Flag::Unflagged => {
                    p.line_segment([center - vec2(6., 0.), center + vec2(6., 0.)], stroke);
                }
            }
        }) {
            *action = Some(Action::Flag(flag));
        }
    }
    track.finish(ui, "flags");
}
fn swatches(ui: &mut Ui, width: f32, current: Option<ColorLabel>, action: &mut Option<Action>) {
    let mut track = Track::start(ui);
    let colorblind = crate::v2::colorblind(ui.ctx());
    for (label, text) in LABELS.into_iter().take(5) {
        let on = current == Some(label);
        if control(ui, width, text, on, &mut track, |p, r, c| {
            if colorblind {
                p.circle_filled(r.center(), 9., label_color(label));
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    &text[..1],
                    egui::FontId::proportional(13.),
                    Color32::BLACK,
                );
            } else {
                p.circle_filled(r.center(), 6., label_color(label));
            }
            if on {
                p.circle_stroke(r.center(), 9., (1.6, c));
            }
        }) {
            *action = Some(Action::Label(label));
        }
    }
    track.finish(ui, "colors");
}

#[path = "v2_library_rating_filter.rs"]
mod rating_filter;
pub(in crate::v2_library) use rating_filter::filter_controls;

fn options(app: &mut RpeApp, ui: &mut Ui, active: AssetId) {
    crate::v2::menu(ui);
    let order = app.review.order(app);
    if let Some(i) = order.iter().position(|id| *id == active) {
        ui.label(format!("{} of {}", i + 1, order.len()));
    }
    if app.review.queue.is_empty() {
        if ui
            .add_enabled(order.contains(&active), egui::Button::new("Start review"))
            .clicked()
        {
            app.review.queue = order;
            app.session.select_single(active);
        }
    } else {
        crate::v2::toggle(ui, &mut app.review.advance, "Auto-advance");
        if ui
            .add_enabled(
                !app.review.undo.is_empty(),
                egui::Button::new("Undo decision"),
            )
            .clicked()
        {
            undo(app);
            ui.close();
        }
        if ui.button("Finish review").clicked() {
            app.review.finish();
            ui.close();
        }
    }
}

pub(in crate::v2_library) fn evaluate(app: &mut RpeApp, ui: &mut Ui) {
    let Some(active) = app.session.active_id() else {
        return;
    };
    let Some(asset) = app.asset(active) else {
        return;
    };
    let (rating, flag, label) = (asset.cull.rating, asset.cull.flag, asset.cull.label);
    let mut action = None;
    let multi = app.session.selection_len() > 1;
    let library = app.session.module() == Module::Library;
    ui.spacing_mut().item_spacing.x = 0.;
    ui.spacing_mut().button_padding.x = 4.;
    ui.spacing_mut().interact_size.y = 36.;
    let w = ui.available_width();
    let compact = w < 444. || multi;
    let narrow = w < 312.;
    let count = if narrow {
        5.
    } else if compact {
        8.
    } else {
        13.
    };
    let spacing = if w > 440. { 14. } else { 8. };
    let actions = if library { 38. } else { 38. + 34. };
    let reserve = spacing
        * (if narrow {
            1.
        } else if compact {
            2.
        } else {
            3.
        });
    let width = ((w - reserve - actions - if multi { 42. } else { 0. }) / count).clamp(18., 36.);
    ui.horizontal(|ui| {
        if multi {
            ui.label(format!("×{}", app.session.selection_len()))
                .on_hover_text("Apply to all selected photos");
        }
        let mut track = Track::start(ui);
        for n in 1..=5 {
            let on = n <= rating;
            if control(
                ui,
                width,
                &format!("{n}★"),
                n == rating,
                &mut track,
                |p, r, c| star(p, r, c, on),
            ) {
                action = Some(Action::Rate(n));
            }
        }
        track.finish(ui, "stars");
        ui.add_space(6.);
        ui.add_enabled_ui(rating > 0 || multi, |ui| {
            if crate::v2::icon(ui, "Clear rating", "restore")
                .on_disabled_hover_text("Clear rating (already unrated)")
                .clicked()
            {
                action = Some(Action::Rate(0));
            }
        });

        if !narrow {
            ui.add_space(spacing);
            flags(ui, width, Some(flag), &mut action, false);
        }
        if !compact {
            ui.add_space(spacing);
            swatches(ui, width, Some(label), &mut action);
        }
        if !library {
            ui.add_space((ui.available_width() - 34.).max(10.));
            let mut advance = Track::start(ui);
            let enabled = app.review.advance && !app.review.queue.is_empty();
            let clicked = control(ui, 34., "Auto-advance", enabled, &mut advance, |p, r, c| {
                let center = r.center();
                p.add(Shape::convex_polygon(
                    vec![
                        center + vec2(-5., -7.),
                        center + vec2(6., 0.),
                        center + vec2(-5., 7.),
                    ],
                    c,
                    egui::Stroke::NONE,
                ));
                p.line_segment([center + vec2(8., -7.), center + vec2(8., 7.)], (1.6, c));
            });
            let advance_rect = advance.bounds;
            advance.finish(ui, "advance");
            if clicked {
                if !enabled {
                    if app.review.queue.is_empty() || !app.review.queue.contains(&active) {
                        app.review.queue = app.selection_order();
                    }
                    // Auto-advance rates one photo at a time, even when
                    // opening the editor from a multiple selection.
                    app.session.select_single(active);
                }
                app.review.advance = !enabled;
            }
            ui.interact(
                advance_rect,
                ui.id().with("review options"),
                egui::Sense::hover(),
            )
            .context_menu(|ui| options(app, ui, active));
        }
    });
    if narrow {
        ui.horizontal(|ui| flags(ui, 32., Some(flag), &mut action, false));
    }
    if compact {
        ui.horizontal(|ui| swatches(ui, 32., Some(label), &mut action));
    }

    if let Some(action) = action {
        apply_mark(app, action);
    }
}
