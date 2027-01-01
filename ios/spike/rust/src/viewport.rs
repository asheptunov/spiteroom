use eframe::egui::{vec2, Pos2, Rect, Vec2};

pub(super) type Window = (usize, usize, usize, usize);

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Zoom {
    #[default]
    Fit,
    Actual,
    Custom(f32),
}

#[derive(Default)]
pub(super) struct Viewport {
    pub zoom: Zoom,
    pan: Vec2,
}

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    area: Rect,
    source: Vec2,
    pixels_per_point: f32,
}

impl Geometry {
    pub fn new(area: Rect, source: [usize; 2], pixels_per_point: f32) -> Self {
        Self {
            area,
            source: vec2(source[0] as f32, source[1] as f32),
            pixels_per_point,
        }
    }

    fn fit(self) -> f32 {
        ((self.area.width() / self.source.x).min(self.area.height() / self.source.y)
            * self.pixels_per_point)
            .clamp(f32::EPSILON, 1.0)
    }

    fn draw_size(self, zoom: Zoom) -> Vec2 {
        self.source * (self.scale(zoom) / self.pixels_per_point)
    }

    pub fn scale(self, zoom: Zoom) -> f32 {
        match zoom {
            Zoom::Fit => self.fit(),
            Zoom::Actual => 1.0,
            Zoom::Custom(scale) => scale.max(self.fit()),
        }
    }

    pub fn visible_window(self, photo: Rect) -> Window {
        let visible = self.area.intersect(photo);
        let scale = self.source.x / photo.width();
        let start = ((visible.min - photo.min) * scale).floor().max(Vec2::ZERO);
        let end = ((visible.max - photo.min) * scale).ceil().min(self.source);
        (
            start.x as usize,
            start.y as usize,
            (end.x - start.x) as usize,
            (end.y - start.y) as usize,
        )
    }

    pub fn tile_rect(self, photo: Rect, (left, top, width, height): Window) -> Rect {
        let scale = photo.width() / self.source.x;
        Rect::from_min_max(
            photo.min + vec2(left as f32, top as f32) * scale,
            photo.min + vec2((left + width) as f32, (top + height) as f32) * scale,
        )
    }
}

impl Viewport {
    pub fn select(&mut self, zoom: Zoom) {
        self.zoom = zoom;
        self.pan = Vec2::ZERO;
    }

    pub fn image_rect(&mut self, view: Geometry) -> Rect {
        self.clamp_pan(view);
        let size = view.draw_size(self.zoom);
        let rect = Rect::from_center_size(view.area.center() + self.pan, size);
        if view.scale(self.zoom) == 1.0 {
            let pixels = rect.min.to_vec2() * view.pixels_per_point;
            Rect::from_min_size((pixels.round() / view.pixels_per_point).to_pos2(), size)
        } else {
            rect
        }
    }

    pub fn magnify(&mut self, view: Geometry, anchor: Pos2, movement: Vec2, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let old_scale = view.scale(self.zoom);
        self.zoom_to(view, anchor, movement, old_scale * factor);
    }

    pub fn zoom_to(&mut self, view: Geometry, anchor: Pos2, movement: Vec2, scale: f32) {
        let old_scale = view.scale(self.zoom);
        let scale = scale.clamp(view.fit(), 4.0);
        let old_anchor = anchor - movement - view.area.center();
        let new_anchor = anchor - view.area.center();
        self.pan = new_anchor + (self.pan - old_anchor) * (scale / old_scale);
        self.zoom = if scale == view.fit() {
            Zoom::Fit
        } else if scale == 1.0 {
            Zoom::Actual
        } else {
            Zoom::Custom(scale)
        };
        self.clamp_pan(view);
    }

    pub fn translate(&mut self, view: Geometry, movement: Vec2) {
        self.pan += movement;
        self.clamp_pan(view);
    }

    fn clamp_pan(&mut self, view: Geometry) {
        let max_pan = ((view.draw_size(self.zoom) - view.area.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-max_pan, max_pan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    fn geometry() -> Geometry {
        Geometry::new(
            Rect::from_min_size(pos2(13.0, 25.0), vec2(700.0, 600.0)),
            [6_000, 4_000],
            2.0,
        )
    }

    #[test]
    fn native_zoom_uses_one_display_pixel_per_raw_pixel() {
        let view = geometry();
        let mut viewport = Viewport::default();
        assert!((viewport.image_rect(view).size() - vec2(700.0, 466.66666)).length() < 0.001);
        viewport.select(Zoom::Actual);
        let photo = viewport.image_rect(view);
        assert_eq!(photo.size(), vec2(3_000.0, 2_000.0));
        assert_eq!(view.visible_window(photo), (2_300, 1_400, 1_400, 1_200));
        let tile = view.tile_rect(photo, view.visible_window(photo));
        assert_eq!(tile, view.area);
    }

    #[test]
    fn adjacent_tiles_share_edges_at_fractional_zoom() {
        let view = geometry();
        let mut viewport = Viewport::default();
        viewport.select(Zoom::Custom(0.371));
        let photo = viewport.image_rect(view);
        let left = view.tile_rect(photo, (1024, 512, 512, 512));
        let right = view.tile_rect(photo, (1536, 512, 512, 512));
        let below = view.tile_rect(photo, (1024, 1024, 512, 512));
        assert_eq!(left.right(), right.left());
        assert_eq!(left.bottom(), below.top());
    }

    #[test]
    fn pinch_keeps_the_same_source_point_under_the_moving_anchor() {
        let view = geometry();
        let mut viewport = Viewport::default();
        viewport.select(Zoom::Actual);
        let before = viewport.image_rect(view);
        let anchor = view.area.center() + vec2(80.0, -40.0);
        let travel = vec2(32.0, -12.0);
        viewport.magnify(view, anchor + travel, travel, 1.5);
        let after = viewport.image_rect(view);
        assert_eq!(
            (anchor - before.min) / before.width(),
            (anchor + travel - after.min) / after.width()
        );
    }
}
