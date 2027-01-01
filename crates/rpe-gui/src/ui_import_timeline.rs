//! Shared time coordinates: compress long gaps so month-spanning imports
//! still reveal the individual runs. Equal timestamps share one density tick.
use super::{Section, View};
use crate::v2;
use egui::{pos2, vec2, Align, Color32, Layout, Rect, Sense, Ui, UiBuilder};

pub(super) fn axis(times: &[i64]) -> Vec<f32> {
    let mut x = 0.;
    let mut last = None;
    let mut xs = Vec::with_capacity(times.len());
    for &t in times {
        if let Some(prev) = last {
            let delta = t.abs_diff(prev) as f32;
            x += delta.min(900.).sqrt();
        }
        last = Some(t);
        xs.push(x);
    }
    for v in &mut xs {
        *v = if x > 0. { *v / x } else { 0.5 };
    }
    xs
}
fn accent(ui: &Ui) -> Color32 {
    if v2::light(ui.ctx()) {
        Color32::from_rgb(172, 98, 0)
    } else {
        Color32::from_rgb(255, 203, 66)
    }
}
fn density(ui: &Ui, rect: Rect, s: &Section, hover: Option<usize>) {
    let rect = rect.shrink2(vec2(9., 0.));
    let bins = (rect.width() / 5.).max(2.) as usize;
    let mut counts = vec![0usize; bins];
    let mut active = None;
    for (&idx, &fraction) in s.ids.iter().zip(&s.ticks) {
        let bin = (fraction * (bins - 1) as f32).round() as usize;
        counts[bin] += 1;
        if hover == Some(idx) {
            active = Some(bin);
        }
    }
    let ink = ui.visuals().strong_text_color();
    let painter = ui.painter_at(rect.expand(3.));
    let duration = if v2::motion(ui.ctx()) { 0.13 } else { 0. };
    let glow = ui
        .ctx()
        .animate_bool_with_time(s.key.with("brush"), active.is_some(), duration);
    let id = s.key.with("tick");
    if let Some(bin) = active {
        ui.data_mut(|d| d.insert_temp(id, bin as f32 / (bins - 1) as f32));
    }
    let at = ui.data(|d| d.get_temp::<f32>(id)).map(|x| {
        if duration > 0. {
            ui.ctx()
                .animate_value_with_time(s.key.with("travel"), x, duration)
        } else {
            x
        }
    });
    let y = rect.center().y + 3.;
    for (n, &count) in counts.iter().enumerate() {
        let fraction = n as f32 / (bins - 1) as f32;
        let x = egui::lerp(rect.x_range(), fraction);
        let dist = (fraction - at.unwrap_or(-1.)).abs() * rect.width();
        let wave = glow * (1. - dist / 52.).max(0.).powi(2);
        let (base, alpha) = if count == 0 {
            (2., 0.15)
        } else {
            (6. + (count as f32).log2().min(5.) * 1.4, 0.42)
        };
        let height = base + (17. - base) * wave;
        painter.rect_filled(
            Rect::from_center_size(pos2(x, y), vec2(2., height)),
            1.,
            ink.gamma_multiply(alpha + 0.32 * wave),
        );
    }
    if let Some(at) = at.filter(|_| glow > 0.) {
        let x = egui::lerp(rect.x_range(), at);
        let gold = accent(ui).gamma_multiply(glow);
        painter.rect_filled(
            Rect::from_center_size(pos2(x, y), vec2(3., 8. + 12. * glow)),
            2.,
            gold,
        );
        let label_id = s.key.with("clock");
        if let Some(time) = s.hovered_time.as_deref().filter(|_| active.is_some()) {
            ui.data_mut(|d| d.insert_temp(label_id, super::dates::clock(time)));
        }
        if let Some(text) = ui.data(|d| d.get_temp::<String>(label_id)) {
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.), gold);
            let width = galley.size().x;
            if width <= rect.width() {
                let left = (x - width / 2.).clamp(rect.left(), rect.right() - width);
                painter.galley(pos2(left, y - 9. - galley.size().y), galley, gold);
            }
        }
    }
}

struct Slots {
    left: Rect,
    track: Rect,
    when: Rect,
    caret: Rect,
}
fn slots(rect: Rect) -> Slots {
    let w = rect.width();
    let right = rect.right() - 32.;
    let date_w = (w * 0.32).min(294.);
    let left_w = (w * 0.37).clamp(176., 340.).min((w - 80.).max(0.));
    let left = rect.with_max_x(rect.left() + left_w);

    let when = rect
        .with_min_x((right - date_w).max(left.right()))
        .with_max_x(right);
    let track = rect
        .with_min_x(left.right() + 6.)
        .with_max_x(when.left() - 6.);
    let caret = rect.with_min_x(right);
    Slots {
        left,
        track,
        when,
        caret,
    }
}

fn toggle(view: &mut View, s: &Section) {
    if !view.closed.remove(&s.collapse_key) {
        view.closed.insert(s.collapse_key);
    }
}
fn title(ui: &mut Ui, rect: Rect, view: &mut View, s: &Section) {
    let mut row = ui.new_child(
        UiBuilder::new()
            .id_salt(s.key)
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 4.;
    row.spacing_mut().interact_size.y = 32.;
    let text = view
        .names
        .get(&s.ids)
        .map_or(s.title.as_str(), |p| p.0.as_str())
        .to_owned();
    if view.editing.as_ref().is_some_and(|(id, _)| *id == s.key) {
        let draft = &mut view.editing.as_mut().unwrap().1;
        let width = (rect.width() - 76.).clamp(40., 244.);
        let edit = v2::field(&row, draft)
            .desired_width(width)
            .hint_text("Shoot name");
        let r = row.add_sized([width, 32.], edit);
        if std::mem::take(&mut view.focus) {
            r.request_focus();
        }
        let save = !draft.trim().is_empty();
        let ok = row
            .add_enabled_ui(save, |ui| v2::icon(ui, "Save shoot name", "check"))
            .inner
            .clicked();
        let cancel = v2::icon(&mut row, "Cancel rename", "close").clicked();
        // Single-line fields surrender focus on Enter, as in the shared rename dialog.
        if save && (ok || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))) {
            let name = draft.trim().to_owned();
            view.rename(s, name);
        } else if cancel {
            view.editing = None;
        }
    } else {
        let width = (rect.width() - if s.editable { 76. } else { 0. }).max(1.);
        let natural = row
            .painter()
            .layout_no_wrap(
                text.clone(),
                egui::TextStyle::Button.resolve(row.style()),
                row.visuals().text_color(),
            )
            .size()
            .x
            + 32.;
        let pill = egui::Button::new(egui::RichText::new(&text).strong())
            .corner_radius(16.)
            .truncate();
        if row
            .add_sized([width.min(natural), 32.], pill)
            .on_hover_text(format!("{text}  {}", s.detail))
            .clicked()
        {
            toggle(view, s);
        }
        if s.editable
            && v2::icon(&mut row, "Rename shoot", "pencil")
                .on_hover_text(if s.existing.is_some() {
                    "Rename the existing shoot when importing"
                } else {
                    "Name this shoot"
                })
                .clicked()
        {
            view.editing = Some((s.key, text));
            view.focus = true;
        }
        if s.editable {
            super::manual::menu(&mut row, view, s);
        }
    }
}

pub(crate) fn header(ui: &mut Ui, rect: Rect, view: &mut View, s: &Section) {
    let slots = slots(rect);
    title(ui, slots.left, view, s);
    let count = s.ids.len();
    let unit = if count == 1 { "photo" } else { "photos" };
    let mut label = format!("{count} {unit}");
    if !s.relative.is_empty() {
        label.push_str(" · ");
        label.push_str(&s.relative);
    }
    if !s.ticks.is_empty() && slots.track.width() > 32. {
        density(ui, slots.track, s, view.hovered);
        ui.interact(slots.track, s.key.with("timeline"), Sense::hover())
            .on_hover_text(format!(
                "{}
Taller ticks show more photos. Long pauses are compressed.",
                s.detail
            ));
    }
    if slots.when.width() > 20. {
        let mut right = ui.new_child(
            UiBuilder::new()
                .id_salt(s.key.with("date"))
                .max_rect(slots.when)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right
            .add(egui::Label::new(egui::RichText::new(&label).weak()).truncate())
            .on_hover_text(format!("{label}  {}", s.detail));
    }
    let button = ui.interact(slots.caret, s.key.with("arrow"), Sense::click());
    if button.clicked() {
        toggle(view, s);
    }
    let open = !view.closed.contains(&s.collapse_key);
    button.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, &s.title)
    });
    let ink = if button.hovered() || button.has_focus() {
        ui.visuals().hyperlink_color
    } else {
        ui.visuals().strong_text_color()
    };
    v2::draw_caret(
        ui.painter(),
        ui.id().with(s.collapse_key),
        slots.caret.center(),
        open,
        ink,
    );
    button.on_hover_text(if open {
        "Collapse group"
    } else {
        "Expand group"
    });
}
#[test]
fn import_header_has_stable_inline_slots() {
    for width in [460., 640., 840., 1260., 2200.] {
        let s = slots(Rect::from_min_size(pos2(0., 0.), vec2(width, 40.)));
        assert!(s.left.width() <= 340. && s.left.right() < s.track.left());
        assert!(s.track.width() > 32. && s.track.right() < s.when.left());
        assert_eq!(s.when.right(), s.caret.left());
        assert_eq!(s.track.center().y, s.left.center().y);
    }
}
#[test]
fn shared_axis_separates_months_without_flattening_bursts() {
    let x = axis(&[10, 10, 11, 100, 10_000_000, 10_000_001]);
    assert_eq!(x[0], x[1]);
    assert!(x[2] > 0.01 && x[3] < x[4] && x[4] < x[5]);
    assert_eq!(x[5], 1.);
    assert_eq!(axis(&[0, 0]), vec![0.5, 0.5]);
}
