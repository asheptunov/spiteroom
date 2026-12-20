//! One hit area, focus target and accessible label for icon + text pills.
use egui::{vec2, Atom, Button, Id, Pos2, Response, Shape, Ui, Vec2};
use rpe_catalog::{SortKey, SortOrder};
#[derive(Clone, Copy)]
pub(crate) enum Symbol {
    Download,
    Retry,
    Clock,
    Stopwatch,
    Star,
    File,
    Up,
    Down,
}

pub(crate) fn action(ui: &mut Ui, label: &str, symbol: Symbol) -> Response {
    pill(ui, Button::new, label, symbol)
}
fn pill<'a>(
    ui: &mut Ui,
    build: impl FnOnce((Atom<'a>, &'a str)) -> Button<'a>,
    label: &'a str,
    symbol: Symbol,
) -> Response {
    let id = Id::new("icon");
    let result = build((Atom::custom(id, Vec2::splat(17.)), label))
        .gap(6.)
        .atom_ui(ui);
    if let Some(rect) = result.rect(id) {
        draw(ui, rect.center(), symbol);
    }
    result.response
}
pub(crate) fn sort(ui: &mut Ui, key: SortKey, active: bool, label: &str) -> Response {
    let glyph = match key {
        SortKey::CaptureTime => Symbol::Clock,
        SortKey::ImportTime => Symbol::Stopwatch,
        SortKey::Rating => Symbol::Star,
        SortKey::Filename => Symbol::File,
        _ => return ui.selectable_label(active, label),
    };
    pill(ui, |a| Button::selectable(active, a), label, glyph)
}
pub(crate) fn arrow(ui: &Ui, c: Pos2, order: SortOrder) {
    draw(
        ui,
        c,
        if order == SortOrder::Asc {
            Symbol::Up
        } else {
            Symbol::Down
        },
    );
}
fn draw(ui: &Ui, c: Pos2, symbol: Symbol) {
    let p = ui.painter();
    let stroke = egui::Stroke::new(1.5, ui.visuals().text_color());
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
            stroke,
        ));
    };
    match symbol {
        Symbol::Download | Symbol::Down | Symbol::Up => {
            let y = if matches!(symbol, Symbol::Up) {
                -1.
            } else {
                1.
            };
            let d = if matches!(symbol, Symbol::Download) {
                line(&[(-6., 5.), (-6., 7.), (6., 7.), (6., 5.)]);
                2.
            } else {
                6. * y
            };
            line(&[(0., -6. * y), (0., d)]);
            line(&[(-4., d - 4. * y), (0., d), (4., d - 4. * y)]);
        }
        Symbol::Retry => {
            p.add(Shape::line(
                (0..=24)
                    .map(|i| c + Vec2::angled(0.15 + i as f32 * 0.22) * 6.)
                    .collect(),
                stroke,
            ));
            line(&[(0., -4.), (5., -4.), (5., -8.)]);
        }
        Symbol::Clock | Symbol::Stopwatch => {
            if matches!(symbol, Symbol::Stopwatch) {
                line(&[(-2., -8.), (2., -8.)]);
                line(&[(4., -4.), (6., -6.)]);
            }
            p.circle_stroke(c, 6., stroke);
            line(&[(0., -4.), (0., 0.), (3., 2.)]);
        }
        Symbol::Star => {
            p.add(Shape::closed_line(
                (0..10)
                    .map(|i| {
                        c + Vec2::angled((i as f32 / 5. - 0.5) * std::f32::consts::PI)
                            * if i % 2 == 0 { 7. } else { 3.5 }
                    })
                    .collect(),
                stroke,
            ));
        }
        Symbol::File => line(&[
            (-5., -7.),
            (1., -7.),
            (5., -3.),
            (5., 7.),
            (-5., 7.),
            (-5., -7.),
        ]),
    }
}
