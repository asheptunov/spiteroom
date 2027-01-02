use eframe::egui::{self, Color32, Rect, TextureHandle, Vec2};

use crate::{
    gestures::TrackpadGesture,
    render::{Detail, Preview, RenderWorker},
};

use super::{
    canvas_input::{CanvasInput, Direction, ToolPointer},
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
    input: CanvasInput,
    pub navigation: Option<Direction>,
    pub crop_preview: bool,
    supports_native_detail: bool,
    supports_reduced_detail: bool,
}

impl Photo {
    pub fn set_fit(&mut self, ctx: &egui::Context, preview: &Preview) {
        self.source = Some([preview.full_width, preview.full_height]);
        self.supports_native_detail = preview.supports_native_detail;
        self.supports_reduced_detail = preview.supports_reduced_detail;
        self.fit = Some(upload(
            ctx,
            self.fit.take(),
            "RAW fit preview",
            [preview.width, preview.height],
            preview.screen_rgba.as_deref().unwrap_or(&preview.rgba),
        ));
    }

    pub fn accept_tile(&mut self, ctx: &egui::Context, detail: &Detail, edit: u64) -> bool {
        self.tiles.accept(ctx, detail, edit)
    }

    pub fn clear_fit(&mut self) {
        self.fit = None;
        self.tiles = Tiles::default();
    }

    pub fn clear_detail(&mut self, worker: &RenderWorker) {
        self.tiles.clear(worker);
    }

    pub fn select_zoom(&mut self, zoom: Zoom) {
        self.input.cancel_motion();
        self.viewport.select(zoom);
    }

    pub fn zoom_by(&mut self, area: Rect, ctx: &egui::Context, factor: f32) {
        if let Some(view) = self.geometry(area, ctx) {
            self.input.cancel_motion();
            self.viewport
                .magnify(view, area.center(), Vec2::ZERO, factor);
            ctx.request_repaint();
        }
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

    pub fn image_rect(&mut self, area: Rect, ctx: &egui::Context) -> Option<Rect> {
        let geometry = self.geometry(area, ctx)?;
        Some(self.viewport.image_rect(geometry))
    }

    pub fn take_tool_events(&mut self) -> Vec<ToolPointer> {
        self.input.take_tool_events()
    }

    pub fn paint_crop(&self, ui: &egui::Ui, area: Rect, image: Rect, crop: rpe_core::Crop) {
        if let Some(texture) = &self.fit {
            super::crop_ui::paint_image(
                &ui.painter().with_clip_rect(area),
                texture.id(),
                image,
                crop,
            );
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        worker: &RenderWorker,
        settled_edit: Option<u64>,
        overlay: Option<&TextureHandle>,
        trackpad: Vec<TrackpadGesture>,
        tool_active: bool,
    ) -> Option<ViewDetail> {
        self.navigation = None;
        let ctx = ui.ctx();
        if !area.is_positive() {
            return None;
        }
        let source = self.source?;
        let geometry = self.geometry(area, ctx)?;
        let response = ui.interact(area, ui.id().with("photo"), egui::Sense::click_and_drag());
        self.navigation = self.input.navigate(
            &response,
            area,
            geometry,
            &mut self.viewport,
            trackpad,
            tool_active,
        );
        let image = self.viewport.image_rect(geometry);
        let texture = self.fit.as_ref()?;
        let painter = ui.painter().with_clip_rect(area);
        if self.crop_preview {
            // Crop paints after consuming this frame's tool events, so the
            // texture and guides always reflect the same geometry.
            self.tiles.pause(worker);
            return None;
        }
        painter.image(texture.id(), image, UV, Color32::WHITE);

        let visible = geometry.visible_window(image);
        let scale = target_scale(
            source,
            texture.size()[0],
            geometry.scale(self.viewport.zoom),
            visible,
        )
        .filter(|&scale| {
            if scale == 1 {
                self.supports_native_detail
            } else {
                self.supports_reduced_detail
            }
        });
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
}
