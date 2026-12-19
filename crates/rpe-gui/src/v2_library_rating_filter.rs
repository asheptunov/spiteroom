use super::*;
use crate::library_filter::RatingOp;

fn symbol(p: &egui::Painter, r: Rect, c: Color32, op: RatingOp) {
    use RatingOp::*;
    let center = r.center();
    let line = |a, b| {
        p.line_segment([center + a, center + b], (1.65, c));
    };
    if matches!(op, Exactly | NotEqual) {
        for y in [-2.5, 2.5] {
            line(vec2(-6., y), vec2(6., y));
        }
        if op == NotEqual {
            line(vec2(-4., 7.), vec2(4., -7.));
        }
    } else {
        let x = if matches!(op, Greater | AtLeast) {
            5.
        } else {
            -5.
        };
        let y = if matches!(op, AtMost | AtLeast) {
            line(vec2(-5., 6.), vec2(5., 6.));
            -2.
        } else {
            0.
        };
        for d in [-5., 5.] {
            line(vec2(x, y), vec2(-x, y + d));
        }
    }
}

pub(in crate::v2_library) fn filter_controls(
    ui: &mut Ui,
    filter: &mut CullFilter,
    op: &mut RatingOp,
) {
    use RatingOp::*;
    let stars = match filter.rating {
        Some(
            RatingFilter::AtLeast(n)
            | RatingFilter::AtMost(n)
            | RatingFilter::Exactly(n)
            | RatingFilter::NotEqual(n)
            | RatingFilter::Greater(n)
            | RatingFilter::Less(n),
        ) => n,
        _ => 0,
    };
    let mut action = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.;
        let w = ((ui.available_width() - 96.) / 5.).clamp(19., 38.);
        ui.horizontal(|ui| {
            let mut track = Track::start(ui);
            for option in [Less, AtMost, Exactly, NotEqual, AtLeast, Greater] {
                if control(
                    ui,
                    w,
                    option.describe(),
                    option == *op,
                    &mut track,
                    |p, r, c| symbol(p, r, c, option),
                ) {
                    *op = option;
                    if stars != 0 {
                        filter.rating = Some(op.apply(stars));
                    }
                }
            }
            track.finish(ui, "comparison");
        });
        ui.horizontal_wrapped(|ui| {
            let mut track = Track::start(ui);
            for n in 1..=5 {
                if control(
                    ui,
                    w,
                    &format!("{n}★"),
                    stars == n,
                    &mut track,
                    |p, r, c| star(p, r, c, stars == 0 || n <= stars),
                ) {
                    filter.rating = (stars != n).then_some(op.apply(n));
                }
            }
            track.finish(ui, "stars");
            ui.add_space(8.);
            let on = filter.rating == Some(RatingFilter::Unrated);
            if ui.selectable_label(on, "Unrated").clicked() {
                filter.rating = (!on).then_some(RatingFilter::Unrated);
            }
        });
        ui.horizontal(|ui| flags(ui, w, filter.flag, &mut action, true));
        ui.horizontal_wrapped(|ui| {
            swatches(ui, w, filter.label, &mut action);
            ui.add_space(8.);
            let on = filter.label == Some(ColorLabel::None);
            if ui.selectable_label(on, "Unlabeled").clicked() {
                filter.label = (!on).then_some(ColorLabel::None);
            }
        });
    });
    match action {
        Some(Action::Flag(f)) => filter.flag = (filter.flag != Some(f)).then_some(f),
        Some(Action::Label(l)) => filter.label = (filter.label != Some(l)).then_some(l),
        _ => {}
    }
}
