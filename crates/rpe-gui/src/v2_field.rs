//! Every text box in the app. New UI rounds the corners, so the text has to
//! start further in. `clippy.toml` keeps plain egui text boxes out.
use egui::{Margin, Response, TextBuffer, TextEdit, Ui};

/// One line of text.
#[expect(clippy::disallowed_methods, reason = "the shared text box itself")]
pub(crate) fn field<'a>(ui: &Ui, text: &'a mut dyn TextBuffer) -> TextEdit<'a> {
    inset(ui, TextEdit::singleline(text), 7)
}

/// Several lines of text.
#[expect(clippy::disallowed_methods, reason = "the shared text box itself")]
pub(crate) fn text_area<'a>(ui: &Ui, text: &'a mut dyn TextBuffer) -> TextEdit<'a> {
    inset(ui, TextEdit::multiline(text), 10)
}

/// A fixed-size scrollable multi-line text box. The outer rounded frame and
/// text wrap width stay constant when scrolling begins, and the outer frame is
/// registered as the keyboard focus target so the ring stays concentric and
/// unclipped.
pub(crate) fn scrollable_text_area<'a>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    rows: usize,
    max_height: f32,
    text: &'a mut dyn TextBuffer,
    configure: impl FnOnce(TextEdit<'a>) -> TextEdit<'a>,
) -> Response {
    let v2 = super::enabled(ui.ctx());
    let mutable = text.is_mutable();
    let width = ui.available_width().max(24.);
    let outer_margin = if v2 {
        Margin {
            left: 16,
            right: 6,
            top: 10,
            bottom: 10,
        }
    } else {
        Margin::symmetric(4, 2)
    };
    let bar_gutter: i8 = if v2 { 12 } else { 10 };
    let inner_w = (width - outer_margin.sum().x).max(8.);
    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(1.);
    let margin_y = outer_margin.sum().y;
    let max_viewport = (max_height - margin_y).max(row_height);
    let viewport_h = (rows.max(1) as f32 * row_height + 2.).min(max_viewport);
    let inner_rows = ((viewport_h - 2.).max(1.) / row_height).floor().max(1.) as usize;
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::NONE.inner_margin(outer_margin).show(ui, |ui| {
        ui.set_width(inner_w);
        ui.set_min_height(viewport_h);
        ui.set_max_height(viewport_h);
        ui.spacing_mut().scroll.floating_allocated_width = 0.;
        egui::ScrollArea::vertical()
            .id_salt(id_salt)
            .auto_shrink([false, false])
            .min_scrolled_height(viewport_h)
            .max_height(viewport_h)
            .show(ui, |ui| {
                let edit = configure(
                    #[expect(clippy::disallowed_methods, reason = "the shared text box itself")]
                    TextEdit::multiline(text),
                )
                .frame(egui::Frame::NONE.inner_margin(Margin {
                    left: 0,
                    right: bar_gutter,
                    top: 0,
                    bottom: 0,
                }))
                .desired_rows(inner_rows)
                .desired_width(f32::INFINITY);
                ui.add(edit)
            })
            .inner
    });
    let outer_rect = inner.response.rect;
    let response = inner.inner;
    // Clicking the rounded padding around the text focuses the editor.
    if mutable
        && response.enabled()
        && !response.clicked()
        && ui.rect_contains_pointer(outer_rect)
        && ui.input(|i| i.pointer.primary_clicked())
    {
        response.request_focus();
    }
    let hovered = response.hovered() || ui.rect_contains_pointer(outer_rect);
    let visuals = if !mutable {
        &ui.style().visuals.widgets.inactive
    } else if response.has_focus() {
        &ui.style().visuals.widgets.active
    } else if hovered {
        &ui.style().visuals.widgets.hovered
    } else {
        &ui.style().visuals.widgets.inactive
    };
    let (fill, stroke) = if mutable {
        let fill = ui.visuals().text_edit_bg_color();
        let stroke = if response.has_focus() {
            ui.visuals().selection.stroke
        } else {
            visuals.bg_stroke
        };
        (fill, stroke)
    } else {
        (egui::Color32::TRANSPARENT, visuals.bg_stroke)
    };
    let corner_radius = visuals.corner_radius;
    ui.painter().set(
        bg,
        egui::epaint::RectShape::new(
            outer_rect,
            corner_radius,
            fill,
            stroke,
            egui::StrokeKind::Inside,
        ),
    );
    crate::v2_focus::target(
        ui.ctx(),
        response.id,
        ui.layer_id(),
        outer_rect,
        ui.clip_rect().intersect(outer_rect),
        corner_radius,
    );
    response
}

fn inset<'a>(ui: &Ui, edit: TextEdit<'a>, vertical: i8) -> TextEdit<'a> {
    if super::enabled(ui.ctx()) {
        edit.margin(Margin::symmetric(16, vertical))
    } else {
        edit
    }
}

#[test]
fn text_starts_clear_of_the_rounded_corners() {
    let ctx = egui::Context::default();
    super::enable(&ctx, true);
    let _ = ctx.run_ui(Default::default(), |ui| {
        let radius = f32::from(ui.visuals().widgets.inactive.corner_radius.nw);
        let (mut one, mut many) = (String::from("a"), String::from("a\nb\nc"));
        for (edit, lines) in [(field(ui, &mut one), 1), (text_area(ui, &mut many), 3)] {
            let out = edit.show(ui);
            let outer = out.response.response.rect;
            let gap = out.galley_pos - outer.min;
            // The corner cannot be rounder than half the box.
            let radius = radius.min(outer.height() / 2.);
            // How far the corner reaches in at the top of the first letters.
            let above = (radius - gap.y).max(0.);
            let corner = radius - (radius * radius - above * above).sqrt();
            assert!(gap.x >= corner + 8., "{lines} lines: {gap:?}, {corner}");
        }
    });
}

#[test]
fn scrollable_text_area_keeps_fixed_size_and_width_when_scrolling() {
    for gallery in [true, false] {
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, text: &mut String| {
                ui.set_width(480.);
                let resp = scrollable_text_area(ui, "desc", 6, 160., text, |e| e);
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new("inner_rect"), resp.rect);
                });
            },
            String::from("short"),
        );
        super::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(560., 300.));
        h.run_steps(4);
        let read_outer = |h: &egui_kittest::Harness<'_, String>| {
            h.output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.rect.width() > 400. && r.rect.height() > 80. => {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("outer frame rect")
        };
        let short_outer = read_outer(&h);
        let short_inner: egui::Rect = h
            .ctx
            .data(|d| d.get_temp(egui::Id::new("inner_rect")))
            .unwrap();

        *h.state_mut() = (0..25)
            .map(|i| format!("Line {i}: enough words to wrap and overflow the fixed box height."))
            .collect::<Vec<_>>()
            .join("\n");
        h.run_steps(15);
        let long_outer = read_outer(&h);
        let long_inner: egui::Rect = h
            .ctx
            .data(|d| d.get_temp(egui::Id::new("inner_rect")))
            .unwrap();

        assert!(
            (short_outer.width() - long_outer.width()).abs() < 0.5,
            "gallery={gallery}: outer width changed {} -> {}",
            short_outer.width(),
            long_outer.width()
        );
        assert!(
            (short_outer.height() - long_outer.height()).abs() < 0.5,
            "gallery={gallery}: outer height changed {} -> {}",
            short_outer.height(),
            long_outer.height()
        );
        assert!(
            (short_inner.width() - long_inner.width()).abs() < 0.5,
            "gallery={gallery}: inner text width changed {} -> {}",
            short_inner.width(),
            long_inner.width()
        );
        assert!(
            long_inner.height() > 160.,
            "gallery={gallery}: expected overflowing content, got {}",
            long_inner.height()
        );
    }
}

#[test]
fn scrollable_text_area_focus_ring_matches_outer_frame_and_corners() {
    let ring_colors = [
        egui::Color32::from_rgb(130, 190, 255),
        egui::Color32::from_rgb(0, 90, 200),
    ];
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, text: &mut String| {
                ui.set_width(480.);
                let resp = scrollable_text_area(ui, "desc", 6, 160., text, |e| e);
                ui.ctx().data_mut(|d| {
                    d.insert_temp(egui::Id::new("edit_id"), resp.id);
                });
                crate::v2_focus::finish_frame(ui.ctx());
            },
            (0..25)
                .map(|i| format!("Line {i}: overflow content"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        super::enable(&h.ctx, true);
        h.ctx.set_theme(theme);
        h.set_size(egui::vec2(560., 300.));
        h.run_steps(4);
        let id: egui::Id = h
            .ctx
            .data(|d| d.get_temp(egui::Id::new("edit_id")))
            .unwrap();
        h.ctx.memory_mut(|m| m.request_focus(id));
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
        let outer = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.rect.width() > 400.
                        && r.rect.height() > 80.
                        && !ring_colors.contains(&r.stroke.color) =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .expect("outer frame");
        let ring = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if ring_colors.contains(&r.stroke.color) => Some(r.clone()),
                _ => None,
            })
            .expect("focus ring");
        assert!(
            (ring.rect.height() - (outer.height() + 4.)).abs() < 2.,
            "{theme:?}: ring height {} should match outer frame {} + 4",
            ring.rect.height(),
            outer.height()
        );
        assert_eq!(
            ring.corner_radius,
            egui::CornerRadius::same(20),
            "{theme:?}: ring corners should be concentric (18 + 2)"
        );
    }
}
