//! Measuring wires grow out from the print. All geometry is stationary, only
//! the visible endpoints and a short glint on each wire change.
use egui::{pos2, Color32, Id, Pos2, Rect, Ui};

const STEP: f32 = 24.;

fn interval(
    index: i32,
    vertical: bool,
    t: f32,
    across: f32,
    origin: Rect,
    outer: Rect,
) -> Option<(f32, f32)> {
    let axis = |p: Pos2| if vertical { p.x } else { p.y };
    let along = |p: Pos2| if vertical { p.y } else { p.x };
    let gap = (across - axis(origin.max))
        .max(axis(origin.min) - across)
        .max(0.);
    let start = along(origin.min);
    let end = along(origin.max);
    let reach = (start - along(outer.min))
        .max(along(outer.max) - end)
        .max(STEP)
        + (axis(outer.max) - axis(origin.max)).max(axis(origin.min) - axis(outer.min));
    // Stable per-wire timing avoids shimmering while the pointer moves.
    let phase = (index * 37 + if vertical { 13 } else { 61 }).rem_euclid(97) as f32 / 97.;
    let travel = reach * (t * (1. + phase * 0.32)).min(1.) - gap;
    (travel >= 0.).then(|| {
        (
            (start - travel).max(along(outer.min)),
            (end + travel).min(along(outer.max)),
        )
    })
}

pub(super) fn grid(ui: &Ui, active: bool) {
    let ctx = ui.ctx();
    let t = if super::motion(ctx) {
        ctx.animate_bool_with_time(Id::new("measuring"), active, 0.31)
    } else {
        f32::from(u8::from(active))
    };
    if t <= 0. {
        return;
    }
    let rect = ui.max_rect();
    let previous = crate::ui_preview::photo_rect(ctx)
        .unwrap_or(rect.shrink(64.))
        .intersect(rect);
    let origin = if previous.is_positive() {
        previous
    } else {
        rect
    };
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let light = super::light(ctx);
    let center = rect.center();
    for vertical in [false, true] {
        let point = |x: f32, y: f32| if vertical { pos2(x, y) } else { pos2(y, x) };
        let axis = |p: Pos2| if vertical { p.x } else { p.y };
        let along = |p: Pos2| if vertical { p.y } else { p.x };
        let n = ((axis(rect.max) - axis(center)) / STEP) as i32;
        for i in -n..=n {
            let x = axis(center) + i as f32 * STEP;
            let Some((lo, hi)) = interval(i, vertical, t, x, origin, rect) else {
                continue;
            };
            let draw = |a, b, alpha: f32| {
                let ink = (alpha * (t * 3.).min(1.)) as u8;
                let color = if light {
                    Color32::from_black_alpha(ink)
                } else {
                    Color32::from_white_alpha(ink)
                };
                ui.painter()
                    .line_segment([point(x, a), point(x, b)], (1., color));
            };
            draw(lo, hi, if i % 5 == 0 { 19. } else { 9. });
            if let Some(p) = pointer.filter(|p| (axis(*p) - x).abs() < 112.) {
                for j in -7..7 {
                    let a = along(p) + 16. * j as f32;
                    let glint = (1. - point(x, a + 8.).distance(p) / 112.).max(0.);
                    if a < hi && a + 16. > lo && glint > 0. {
                        draw(a.max(lo), (a + 16.).min(hi), glint * glint * 38.);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wires_begin_at_print_edges_and_finish_at_window_edges() {
        let outer = Rect::from_min_max(pos2(0., 0.), pos2(900., 600.));
        let photo = outer.shrink(90.);
        assert_eq!(interval(0, true, 0., 450., photo, outer), Some((90., 510.)));
        assert_eq!(interval(0, true, 0., 10., photo, outer), None);
        assert_ne!(
            interval(0, true, 0.1, 450., photo, outer),
            interval(1, true, 0.1, 474., photo, outer)
        );
        assert_eq!(interval(1, true, 1., 10., photo, outer), Some((0., 600.)));
        assert_eq!(interval(1, false, 1., 10., photo, outer), Some((0., 900.)));
    }
}
