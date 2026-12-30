//! Feature maturity is independent of the build channel. Graduate a feature
//! by removing its entry from PREVIEWS. No settings or catalog migration.
use egui::{vec2, Align2, FontId, Pos2, Rect, Response, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Feature {
    Shoots,
    ManagedFolders,
    MoveOriginals,
    Agents,
}
const PREVIEWS: &[Feature] = &[
    Feature::Shoots,
    Feature::ManagedFolders,
    Feature::MoveOriginals,
    Feature::Agents,
];

impl Feature {
    pub(super) fn preview(self) -> bool {
        PREVIEWS.contains(&self)
    }
}

pub(super) fn width(ui: &Ui) -> f32 {
    ui.painter()
        .layout_no_wrap("Preview".into(), font(ui), ui.visuals().text_color())
        .size()
        .x
        .ceil()
        + 12.
}
fn font(ui: &Ui) -> FontId {
    egui::TextStyle::Small.resolve(ui.style())
}

/// The badge belongs to the control. It never takes a separate tab stop.
pub(super) fn paint(ui: &Ui, left: Pos2, control: &Response) -> Rect {
    let ink = ui.visuals().text_color();
    let rect = Rect::from_min_size(left, vec2(width(ui), font(ui).size + 7.))
        .translate(vec2(0., -(font(ui).size + 7.) / 2.));
    ui.painter().rect_stroke(
        rect,
        5,
        Stroke::new(1., ink.gamma_multiply(0.68)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Preview",
        font(ui),
        ink,
    );
    ui.ctx()
        .accesskit_node_builder(control.id, |node| node.set_description("Preview"));
    rect
}

pub(crate) fn toggle(
    ui: &mut Ui,
    checked: &mut bool,
    label: &str,
    feature: Feature,
    hint: &str,
) -> Response {
    let r = if !feature.preview() {
        super::toggle(ui, checked, label)
    } else if super::enabled(ui.ctx()) {
        super::controls::draw_switch(ui, checked, label.into(), label, true, true)
    } else {
        ui.horizontal(|ui| {
            let r = super::toggle(ui, checked, label);
            let (rect, _) =
                ui.allocate_exact_size(vec2(width(ui), font(ui).size + 7.), egui::Sense::hover());
            paint(ui, rect.left_center(), &r);
            r
        })
        .inner
    };
    super::help(r, hint)
}

#[test]
fn import_preview_badges_fit_both_themes_and_follow_the_feature_list() {
    use egui::{Context, Visuals};
    for gallery in [false, true] {
        for dark in [false, true] {
            for width in [260., 340.] {
                let ctx = Context::default();
                super::enable(&ctx, gallery);
                ctx.set_visuals(if dark {
                    Visuals::dark()
                } else {
                    Visuals::light()
                });
                let mut origin = 0.;
                let output = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(width);
                    origin = ui.next_widget_position().x;
                    toggle(
                        ui,
                        &mut true,
                        "Group into shoots",
                        Feature::Shoots,
                        "Group by time.",
                    );
                    toggle(
                        ui,
                        &mut true,
                        "Manage folders",
                        Feature::ManagedFolders,
                        "Organize new photos.",
                    );
                    toggle(
                        ui,
                        &mut true,
                        "Let AI agents work here",
                        Feature::Agents,
                        "Ask an agent.",
                    );
                    super::setting_row(ui, "This import", "Choose a transfer.", |ui| {
                        let w = ui.available_width().min(204.);
                        ui.allocate_ui_with_layout(
                            vec2(w, 36.),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                super::segment_preview(
                                    ui,
                                    ui.id().with("transfer"),
                                    false,
                                    &[(false, "Copy"), (true, "Move")],
                                    true,
                                    Feature::MoveOriginals,
                                    "Choose a transfer.",
                                );
                            },
                        );
                    });
                });
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) => {
                            Some((t.galley.text(), Rect::from_min_size(t.pos, t.galley.size())))
                        }
                        _ => None,
                    })
                    .collect();
                let badges: Vec<_> = labels
                    .iter()
                    .filter(|(name, _)| *name == "Preview")
                    .collect();
                assert_eq!(badges.len(), PREVIEWS.len());
                for (_, badge) in badges {
                    assert!(badge.right() + 6. <= origin + width + 1., "{labels:?}");
                    assert!(
                        labels
                            .iter()
                            .all(|(name, rect)| *name == "Preview"
                                || !rect.intersects(badge.expand(2.))),
                        "{labels:?}"
                    );
                }
            }
        }
    }
}
