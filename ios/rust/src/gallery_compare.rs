//! Compare saved renders at a bounded resolution. Full Develop opens only
//! the selected photo, and the comparison session survives that handoff.
use eframe::egui::{self, pos2, vec2, Color32, Rect, TextureHandle, Ui};
use rpe_catalog::AssetId;

#[derive(Clone, Copy, PartialEq)]
struct LayoutState {
    mode: Layout,
    active: usize,
    divider: f32,
}
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Split,
    Wipe,
    Overlay,
}

pub struct Compare {
    pub ids: [AssetId; 2],
    state: LayoutState,
}

impl Compare {
    pub fn new(ids: [AssetId; 2]) -> Self {
        Self {
            ids,
            state: LayoutState {
                mode: Layout::Split,
                active: 0,
                divider: 0.5,
            },
        }
    }

    pub fn select(&mut self, id: AssetId) {
        if let Some(index) = self.ids.iter().position(|&side| side == id) {
            self.state.active = index;
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        labels: [&str; 2],
        textures: [Option<TextureHandle>; 2],
        unavailable: [bool; 2],
    ) -> Option<AssetId> {
        let wipe = textures[0]
            .as_ref()
            .zip(textures[1].as_ref())
            .is_some_and(|(a, b)| compatible(a.size_vec2(), b.size_vec2()));
        if self.state.mode == Layout::Wipe
            && (unavailable.into_iter().any(|missing| missing)
                || (textures.iter().all(Option::is_some) && !wipe))
        {
            self.state.mode = Layout::Split;
        }
        let mut edit = None;
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (Layout::Split, "Split"),
                (Layout::Wipe, "Wipe"),
                (Layout::Overlay, "Overlay"),
            ] {
                let response = ui.add_enabled(
                    mode != Layout::Wipe || wipe,
                    egui::Button::selectable(self.state.mode == mode, label)
                        .min_size(vec2(72., 44.)),
                );
                if response
                    .on_disabled_hover_text("Wipe needs both previews with the same proportions.")
                    .on_hover_text(match mode {
                        Layout::Split => "Show both photos side by side or stacked.",
                        Layout::Wipe => "Drag the divider to reveal either photo.",
                        Layout::Overlay => "Tap the photo to switch between A and B.",
                    })
                    .clicked()
                {
                    self.state.mode = mode;
                }
            }
            for (index, label) in ["A", "B"].into_iter().enumerate() {
                if ui
                    .add(
                        egui::Button::selectable(self.state.active == index, label)
                            .min_size(vec2(44., 44.)),
                    )
                    .on_hover_text(labels[index])
                    .clicked()
                {
                    self.state.active = index;
                }
            }
            if ui
                .add_sized(
                    [100., 44.],
                    egui::Button::new(if self.state.active == 0 {
                        "Edit A"
                    } else {
                        "Edit B"
                    }),
                )
                .clicked()
            {
                edit = Some(self.ids[self.state.active]);
            }
        });
        if self.state.mode == Layout::Wipe {
            ui.add(
                egui::Slider::new(&mut self.state.divider, 0.0..=1.0)
                    .text("Divider")
                    .show_value(false),
            );
        }
        let (rect, _) =
            ui.allocate_exact_size(ui.available_size().max(vec2(1., 1.)), egui::Sense::hover());
        let panels = split_rects(rect);
        match self.state.mode {
            Layout::Split => {
                for index in 0..2 {
                    let response = ui.interact(
                        panels[index],
                        ui.id().with(("compare-side", index)),
                        egui::Sense::click(),
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            response.enabled(),
                            self.state.active == index,
                            labels[index],
                        )
                    });
                    if response.clicked() {
                        self.state.active = index;
                    }
                    paint(
                        ui,
                        panels[index],
                        textures[index].as_ref(),
                        unavailable[index],
                        labels[index],
                    );
                    if self.state.active == index || response.has_focus() {
                        ui.painter().rect_stroke(
                            panels[index],
                            0.,
                            egui::Stroke::new(2., ui.visuals().selection.stroke.color),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            }
            Layout::Overlay => {
                let response = ui.interact(rect, ui.id().with("overlay"), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        response.enabled(),
                        "Switch comparison photo",
                    )
                });
                if response.clicked() {
                    self.state.active ^= 1;
                }
                let i = self.state.active;
                paint(ui, rect, textures[i].as_ref(), unavailable[i], labels[i]);
            }
            Layout::Wipe => {
                let image = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 30.));
                paint(ui, image, textures[1].as_ref(), unavailable[1], "");
                let x = egui::lerp(image.x_range(), self.state.divider);
                let clip = Rect::from_min_max(image.min, pos2(x, image.bottom()));
                ui.scope(|ui| {
                    ui.set_clip_rect(clip.intersect(ui.clip_rect()));
                    paint(ui, image, textures[0].as_ref(), unavailable[0], "");
                });
                let sides = [
                    Rect::from_min_max(rect.min, pos2((x - 22.).max(rect.left()), image.bottom())),
                    Rect::from_min_max(pos2((x + 22.).min(rect.right()), rect.top()), image.max),
                ];
                for (index, side) in sides.into_iter().enumerate() {
                    if side.width() > 0. {
                        let response = ui.interact(
                            side,
                            ui.id().with(("wipe-side", index)),
                            egui::Sense::click(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::SelectableLabel,
                                response.enabled(),
                                self.state.active == index,
                                labels[index],
                            )
                        });
                        if response.clicked() {
                            self.state.active = index;
                        }
                    }
                    let center = egui::lerp(rect.x_range(), if index == 0 { 0.25 } else { 0.75 });
                    let label_rect = Rect::from_center_size(
                        pos2(center, rect.bottom() - 15.),
                        vec2(rect.width() * 0.5 - 6., 30.),
                    );
                    ui.painter().with_clip_rect(label_rect).text(
                        label_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        labels[index],
                        egui::FontId::proportional(14.),
                        Color32::WHITE,
                    );
                }
                let handle = pos2(x, image.center().y);
                let drag = ui.interact(
                    Rect::from_center_size(handle, vec2(44., image.height())).intersect(image),
                    ui.id().with("wipe"),
                    egui::Sense::drag(),
                );
                if drag.dragged() {
                    if let Some(pos) = drag.interact_pointer_pos() {
                        self.state.divider = ((pos.x - image.left()) / image.width()).clamp(0., 1.);
                    }
                }
                let painter = ui.painter().with_clip_rect(image);
                painter.vline(x, image.y_range(), egui::Stroke::new(2., Color32::WHITE));
                painter.circle_filled(handle, 14., Color32::from_gray(42));
                painter.circle_stroke(handle, 14., egui::Stroke::new(1.5, Color32::WHITE));
                painter.text(
                    handle,
                    egui::Align2::CENTER_CENTER,
                    "↔",
                    egui::FontId::proportional(16.),
                    Color32::WHITE,
                );
            }
        }
        edit
    }
}

fn compatible(a: egui::Vec2, b: egui::Vec2) -> bool {
    ((a / a.max_elem() - b / b.max_elem()).abs().max_elem())
        <= 0.5 / a.max_elem() + 0.5 / b.max_elem()
}
fn split_rects(rect: Rect) -> [Rect; 2] {
    if rect.width() >= rect.height() {
        [
            Rect::from_min_max(rect.min, pos2(rect.center().x - 3., rect.bottom())),
            Rect::from_min_max(pos2(rect.center().x + 3., rect.top()), rect.max),
        ]
    } else {
        [
            Rect::from_min_max(rect.min, pos2(rect.right(), rect.center().y - 3.)),
            Rect::from_min_max(pos2(rect.left(), rect.center().y + 3.), rect.max),
        ]
    }
}

pub fn paint(ui: &Ui, rect: Rect, texture: Option<&TextureHandle>, unavailable: bool, label: &str) {
    let painter = ui.painter();
    painter.rect_filled(rect, 4., Color32::from_gray(22));
    let image_rect = if label.is_empty() {
        rect
    } else {
        Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 30.))
    };
    if let Some(texture) = texture {
        let aspect = texture.size_vec2();
        let scale = (image_rect.width() / aspect.x)
            .min(image_rect.height() / aspect.y)
            .max(0.);
        painter.image(
            texture.id(),
            Rect::from_center_size(image_rect.center(), aspect * scale),
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            image_rect.center(),
            egui::Align2::CENTER_CENTER,
            if unavailable {
                "Preview unavailable"
            } else {
                "Loading preview…"
            },
            egui::FontId::proportional(14.),
            Color32::WHITE,
        );
    }
    if !label.is_empty() {
        painter.with_clip_rect(rect).text(
            pos2(rect.center().x, rect.bottom() - 15.),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(14.),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_wipe_geometry_match_orientation_and_preview_proportions() {
        let wide = Rect::from_min_size(pos2(0., 0.), vec2(800., 400.));
        let tall = Rect::from_min_size(pos2(0., 0.), vec2(400., 800.));
        let [a, b] = split_rects(wide);
        assert!(a.right() < b.left());
        let [a, b] = split_rects(tall);
        assert!(a.bottom() < b.top());
        assert!(compatible(vec2(1600., 1067.), vec2(800., 533.)));
        assert!(!compatible(vec2(1600., 1067.), vec2(1067., 1600.)));
        let mut comparison = Compare::new([10, 20]);
        comparison.select(20);
        assert_eq!(comparison.state.active, 1);
        comparison.select(99);
        assert_eq!(comparison.state.active, 1);
    }
}
