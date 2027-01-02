use eframe::egui::{self, Color32, Rect, TextureHandle, Vec2};

use crate::{
    gestures::{self, TrackpadGesture},
    render::{Detail, Preview, RenderWorker},
};

use super::{
    photo_texture::upload,
    photo_tiles::{target_scale, Coverage, Tiles},
    viewport::{Geometry, Viewport, Zoom},
};

const UV: Rect = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));

pub(super) enum DetailState {
    Preview,
    Loading,
    Refining(usize),
    Ready(usize),
    Unavailable,
}

pub(super) struct ViewDetail {
    pub state: DetailState,
    pub coverage: Option<Coverage>,
}

#[derive(Default)]
pub(super) struct Photo {
    pub viewport: Viewport,
    pub source: Option<[usize; 2]>,
    fit: Option<TextureHandle>,
    tiles: Tiles,
    pinching: bool,
}

impl Photo {
    pub fn set_fit(&mut self, ctx: &egui::Context, preview: &Preview) {
        self.source = Some([preview.full_width, preview.full_height]);
        self.fit = Some(upload(
            ctx,
            self.fit.take(),
            "RAW fit preview",
            [preview.width, preview.height],
            &preview.rgba,
        ));
    }

    pub fn accept_tile(&mut self, ctx: &egui::Context, detail: &Detail, edit: u64) -> bool {
        self.tiles.accept(ctx, detail, edit)
    }

    pub fn clear_detail(&mut self, worker: &RenderWorker) {
        self.tiles.clear(worker);
    }

    pub fn select_zoom(&mut self, zoom: Zoom) {
        self.viewport.select(zoom);
    }

    pub fn pan(&mut self, area: Rect, ctx: &egui::Context, delta: Vec2) {
        if let Some(view) = self.geometry(area, ctx) {
            self.viewport.translate(view, delta);
        }
    }

    pub fn scale(&self, area: Rect, ctx: &egui::Context) -> Option<f32> {
        Some(self.geometry(area, ctx)?.scale(self.viewport.zoom))
    }

    fn geometry(&self, area: Rect, ctx: &egui::Context) -> Option<Geometry> {
        Some(Geometry::new(area, self.source?, ctx.pixels_per_point()))
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        worker: &RenderWorker,
        settled_edit: Option<u64>,
        overlay: Option<&TextureHandle>,
    ) -> Option<ViewDetail> {
        let ctx = ui.ctx();
        let trackpad = gestures::drain(ctx);
        if !area.is_positive() {
            return None;
        }
        let source = self.source?;
        let geometry = self.geometry(area, ctx)?;
        let response = ui.interact(area, ui.id().with("photo"), egui::Sense::click_and_drag());
        self.navigate(&response, area, geometry, trackpad);
        let image = self.viewport.image_rect(geometry);
        let texture = self.fit.as_ref()?;
        let painter = ui.painter().with_clip_rect(area);
        painter.image(texture.id(), image, UV, Color32::WHITE);

        let visible = geometry.visible_window(image);
        let scale = target_scale(
            source,
            texture.size()[0],
            geometry.scale(self.viewport.zoom),
            visible,
        );
        let coverage = match (scale, settled_edit) {
            (Some(scale), Some(edit)) => {
                let coverage = self.tiles.update(worker, edit, visible, source, scale);
                self.tiles.paint(&painter, geometry, image, scale);
                Some(coverage)
            }
            _ => {
                self.tiles.pause(worker);
                None
            }
        };
        if let Some(texture) = overlay {
            painter.image(texture.id(), image, UV, Color32::WHITE);
        }
        let state = match coverage {
            Some(coverage) if coverage.complete() => DetailState::Ready(coverage.scale),
            Some(coverage) if coverage.ready + coverage.failed == coverage.total => {
                DetailState::Unavailable
            }
            Some(coverage) if coverage.ready > 0 => DetailState::Refining(coverage.scale),
            Some(_) => DetailState::Loading,
            None if self.viewport.zoom != Zoom::Fit => DetailState::Preview,
            None => return None,
        };
        Some(ViewDetail { state, coverage })
    }

    fn navigate(
        &mut self,
        response: &egui::Response,
        area: Rect,
        geometry: Geometry,
        trackpad: Vec<TrackpadGesture>,
    ) {
        for gesture in trackpad {
            match gesture {
                TrackpadGesture::Pan { anchor, delta } if area.contains(anchor) => {
                    self.viewport.translate(geometry, delta);
                }
                TrackpadGesture::Pinch { anchor, scale } if area.contains(anchor) => {
                    self.viewport.magnify(geometry, anchor, Vec2::ZERO, scale);
                }
                _ => {}
            }
        }
        let touch = response.ctx.multi_touch();
        let was_pinching = std::mem::replace(&mut self.pinching, touch.is_some());
        if let Some(touch) = touch {
            if area.contains(touch.start_pos) {
                self.viewport.magnify(
                    geometry,
                    touch.center_pos,
                    touch.translation_delta,
                    touch.zoom_delta,
                );
            }
        } else if response.double_clicked() {
            if self.viewport.zoom == Zoom::Fit {
                let anchor = response.interact_pointer_pos().unwrap_or(area.center());
                self.viewport.zoom_to(geometry, anchor, Vec2::ZERO, 1.0);
            } else {
                self.viewport.select(Zoom::Fit);
            }
        } else if response.dragged() && !was_pinching && self.viewport.zoom != Zoom::Fit {
            self.viewport.translate(geometry, response.drag_delta());
        }
    }
}
