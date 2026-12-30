//! egui wraps a shadowed frame in a pair of shapes. Treating only bare
//! rectangles as candidates made the largest visible menu row (sometimes
//! the current selection) become the glass backing on pointer movement.
use egui::{epaint::RectShape, Rect, Shape};

pub(super) fn parts(shape: &Shape) -> Option<(&RectShape, Option<&Shape>)> {
    match shape {
        Shape::Rect(r) => Some((r, None)),
        Shape::Vec(shapes) => match shapes.as_slice() {
            [shadow @ Shape::Rect(s), Shape::Rect(frame)]
                if s.blur_width > 0. && frame.blur_width == 0. =>
            {
                Some((frame, Some(shadow)))
            }
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn outer(rect: Rect, area: Option<Rect>, shadowed: bool) -> bool {
    // A first sizing pass can lack an area. Never promote a child control.
    shadowed || area.is_some_and(|bounds| rect.expand(2.).contains_rect(bounds))
}

#[test]
fn dropdown_highlight_is_never_the_backdrop() {
    let rect = Rect::from_min_size(egui::pos2(12., 15.), egui::vec2(320., 240.));
    for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
        let style = egui::Style {
            visuals,
            ..Default::default()
        };
        let shape = egui::Frame::popup(&style).paint(rect);
        let (frame, shadow) = parts(&shape).unwrap();
        assert!(outer(frame.rect, Some(frame.rect), shadow.is_some()));
        for width in [96., 180., 320.] {
            let row = Shape::rect_filled(
                Rect::from_min_size(rect.min, egui::vec2(width, 34.)),
                12,
                style.visuals.selection.bg_fill,
            );
            let (r, s) = parts(&row).unwrap();
            assert!(!outer(r.rect, Some(frame.rect), s.is_some()));
            assert!(!outer(r.rect, None, false));
        }
    }
}

/// The V2 question is painted into the page itself, not into an Area.
#[test]
fn a_panel_in_the_page_gets_glass() {
    let mut h = egui_kittest::Harness::new_ui(|ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| ui.label("Card"));
    });
    for (gallery, blur) in [(true, true), (true, false), (false, true)] {
        crate::v2::enable(&h.ctx, gallery);
        super::frost::set_enabled(&h.ctx, blur);
        h.run_steps(3);
        let glass = super::glass_color(&h.ctx, 215);
        let found = h.output().shapes.iter().any(|s| {
            matches!(&s.shape, Shape::Vec(v) if v.iter().any(
                |s| matches!(s, Shape::Rect(r) if r.fill == glass)))
        });
        assert_eq!(found, gallery && blur, "{gallery} {blur}");
    }
}
