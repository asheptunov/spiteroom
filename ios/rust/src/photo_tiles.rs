use std::collections::VecDeque;

use eframe::egui::{self, Color32, Painter, Rect, TextureHandle};

use crate::render::{Detail, DetailKey, RenderWorker, DETAIL_TILE_SIDE};

use super::{
    photo_texture::upload,
    viewport::{Geometry, Window},
};

const TEXTURE_LIMIT: usize = 48;
// Retain recent tiles for short zoom reversals and pans back across the viewport.
const RECENT_LIMIT: usize = 8;
const UV: Rect = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));

#[derive(Clone, Copy)]
pub(super) struct Coverage {
    pub scale: usize,
    pub ready: usize,
    pub failed: usize,
    pub total: usize,
}

impl Coverage {
    pub fn complete(self) -> bool {
        self.ready == self.total && self.total != 0
    }
}

struct CachedTile {
    key: DetailKey,
    texture: TextureHandle,
}

#[derive(Default)]
struct Plan {
    visible: Vec<DetailKey>,
    ahead: Vec<DetailKey>,
}

#[derive(Clone, Copy, PartialEq)]
enum PanDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Default)]
struct Pan {
    previous: Option<(Window, usize)>,
    direction: Option<PanDirection>,
}

impl Pan {
    fn update(&mut self, window: Window, scale: usize) -> bool {
        let (x, y, width, height) = window;
        let prior = self.direction;
        self.direction = match self.previous {
            Some(((u, v, w, h), level))
                if scale == level && width.abs_diff(w) <= 2 && height.abs_diff(h) <= 2 =>
            {
                let dx = x.abs_diff(u);
                let dy = y.abs_diff(v);
                if dx.max(dy) < 16 {
                    return false;
                }
                Some(if dx >= dy {
                    if x > u {
                        PanDirection::Right
                    } else {
                        PanDirection::Left
                    }
                } else if y > v {
                    PanDirection::Down
                } else {
                    PanDirection::Up
                })
            }
            _ => None,
        };
        self.previous = Some((window, scale));
        prior != self.direction
    }
}

#[derive(Default)]
pub(super) struct Tiles {
    textures: VecDeque<CachedTile>,
    desired: Plan,
    pending: Plan,
    failed: Vec<DetailKey>,
    pan: Pan,
}

impl Tiles {
    pub fn update(
        &mut self,
        worker: &RenderWorker,
        edit: u64,
        window: Window,
        source: [usize; 2],
        scale: usize,
    ) -> Coverage {
        let changed_direction = self.pan.update(window, scale);
        self.desired = Plan::new(window, source, scale);
        self.desired.prioritize_pan(window, self.pan.direction);
        self.failed
            .retain(|key| self.desired.keys().any(|desired| desired == key));
        let mut missing = Plan::default();
        let mut ready = 0;
        let mut failed = 0;
        for &key in self.desired.visible.iter().rev() {
            if touch(&mut self.textures, key) {
                ready += 1;
            } else if self.failed.contains(&key) {
                failed += 1;
            } else {
                missing.visible.push(key);
            }
        }
        for &key in &self.desired.ahead {
            if !self.failed.contains(&key) && !self.textures.iter().any(|tile| tile.key == key) {
                missing.ahead.push(key);
            }
        }
        let total = self.desired.visible.len();
        if ready == total {
            self.trim_recent();
        }
        // The touch pass runs from the edges toward the center for recency.
        // Submit missing visible tiles in the opposite order.
        missing.visible.reverse();
        if !self.pending.same_keys(&missing)
            || (changed_direction && self.pending.ahead != missing.ahead)
        {
            let keys: Vec<_> = missing.keys().copied().collect();
            if keys.is_empty() {
                worker.clear_detail();
            } else {
                worker.request_tiles(edit, &keys);
            }
            self.pending = missing;
        }
        Coverage {
            scale,
            ready,
            failed,
            total,
        }
    }

    pub fn accept(&mut self, ctx: &egui::Context, detail: &Detail, edit: u64) -> bool {
        if detail.edit_id != edit {
            return false;
        }
        self.pending.remove(detail.key);
        if !detail.has_pixels() {
            if !self.failed.contains(&detail.key) {
                self.failed.push(detail.key);
            }
            return false;
        }
        if touch(&mut self.textures, detail.key) {
            return false;
        }
        let size = [detail.width, detail.height];
        let mut existing = None;
        if self.textures.len() == TEXTURE_LIMIT {
            let mut evictable = self
                .textures
                .iter()
                .enumerate()
                .filter(|(_, tile)| !self.desired.covers(tile.key));
            let Some((oldest, tile)) = evictable.next() else {
                return false;
            };
            let reusable = if tile.texture.size() == size {
                Some(oldest)
            } else {
                evictable
                    .find(|(_, tile)| tile.texture.size() == size)
                    .map(|(index, _)| index)
            };
            existing = self
                .textures
                .remove(reusable.unwrap_or(oldest))
                .map(|tile| tile.texture);
        }
        let texture = upload(ctx, existing, "RAW viewport tile", size, &detail.rgba);
        self.textures.push_back(CachedTile {
            key: detail.key,
            texture,
        });
        true
    }

    pub fn paint(&self, painter: &Painter, geometry: Geometry, photo: Rect, target: usize) {
        let mut visible: Vec<_> = self
            .textures
            .iter()
            .filter_map(|tile| {
                let rect = geometry.tile_rect(photo, tile.key.window);
                rect.intersects(painter.clip_rect()).then_some((tile, rect))
            })
            .collect();
        // Keep previously rendered levels visible while the target fills in.
        // Within the fallback, paint the smallest source blocks on top.
        visible.sort_unstable_by_key(|(tile, _)| {
            (tile.key.scale == target, std::cmp::Reverse(tile.key.scale))
        });
        for (tile, rect) in visible {
            painter.image(tile.texture.id(), rect, UV, Color32::WHITE);
        }
    }

    pub fn pause(&mut self, worker: &RenderWorker) {
        if self.pending.keys().next().is_some() {
            worker.clear_detail();
            self.pending = Plan::default();
        }
        self.desired = Plan::default();
        self.failed.clear();
        self.pan = Pan::default();
        self.trim_recent();
    }

    fn trim_recent(&mut self) {
        let mut to_release = self
            .textures
            .iter()
            .filter(|tile| !self.desired.covers(tile.key))
            .count()
            .saturating_sub(RECENT_LIMIT);
        self.textures.retain(|tile| {
            if to_release == 0 || self.desired.covers(tile.key) {
                true
            } else {
                to_release -= 1;
                false
            }
        });
    }

    pub fn clear(&mut self, worker: &RenderWorker) {
        self.textures.clear();
        self.pause(worker);
    }
}

fn touch(textures: &mut VecDeque<CachedTile>, key: DetailKey) -> bool {
    let Some(index) = textures.iter().position(|tile| tile.key == key) else {
        return false;
    };
    if let Some(tile) = textures.remove(index) {
        textures.push_back(tile);
    }
    true
}

impl Plan {
    fn new((x, y, width, height): Window, source: [usize; 2], scale: usize) -> Self {
        if width == 0 || height == 0 {
            return Self::default();
        }
        let side = DETAIL_TILE_SIDE * scale;
        let left = x / side;
        let right = (x + width - 1) / side;
        let top = y / side;
        let bottom = (y + height - 1) / side;
        let max_x = (source[0] - 1) / side;
        let max_y = (source[1] - 1) / side;
        let mut plan = Self::default();
        for row in top.saturating_sub(1)..=(bottom + 1).min(max_y) {
            for col in left.saturating_sub(1)..=(right + 1).min(max_x) {
                let x = col * side;
                let y = row * side;
                let key = DetailKey {
                    window: (x, y, side.min(source[0] - x), side.min(source[1] - y)),
                    scale,
                };
                if (left..=right).contains(&col) && (top..=bottom).contains(&row) {
                    plan.visible.push(key);
                } else {
                    plan.ahead.push(key);
                }
            }
        }
        let distance = |key: &DetailKey| {
            let (u, v, w, h) = key.window;
            let dx = (u + w / 2).abs_diff(x + width / 2);
            let dy = (v + h / 2).abs_diff(y + height / 2);
            dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
        };
        plan.visible.sort_unstable_by_key(&distance);
        plan.ahead.sort_unstable_by_key(distance);
        plan.ahead
            .truncate(TEXTURE_LIMIT.saturating_sub(plan.visible.len()));
        plan
    }

    fn prioritize_pan(&mut self, (x, y, width, height): Window, direction: Option<PanDirection>) {
        let Some(direction) = direction else {
            return;
        };
        let right = x + width;
        let bottom = y + height;
        // Reorder the same ring so tiles visible after the next bit of travel
        // arrive first. Keep the opposite side available for a reversal.
        self.ahead.sort_by_key(|key| {
            let (u, v, w, h) = key.window;
            let along_x = u < right && u + w > x;
            let along_y = v < bottom && v + h > y;
            let ahead = match direction {
                PanDirection::Left => u + w <= x && along_y,
                PanDirection::Right => u >= right && along_y,
                PanDirection::Up => v + h <= y && along_x,
                PanDirection::Down => v >= bottom && along_x,
            };
            !ahead
        });
    }

    fn keys(&self) -> impl Iterator<Item = &DetailKey> {
        self.visible.iter().chain(&self.ahead)
    }

    fn covers(&self, key: DetailKey) -> bool {
        self.keys().any(|desired| *desired == key)
    }

    fn same_keys(&self, other: &Self) -> bool {
        let same = |a: &[DetailKey], b: &[DetailKey]| {
            a.len() == b.len() && a.iter().all(|key| b.contains(key))
        };
        same(&self.visible, &other.visible) && same(&self.ahead, &other.ahead)
    }

    fn remove(&mut self, key: DetailKey) {
        self.visible.retain(|candidate| *candidate != key);
        self.ahead.retain(|candidate| *candidate != key);
    }
}

pub(super) fn target_scale(
    source: [usize; 2],
    fit_width: usize,
    physical_scale: f32,
    (_, _, width, height): Window,
) -> Option<usize> {
    if source[0] as f32 * physical_scale <= fit_width as f32 * 1.03 {
        return None;
    }
    let wanted = (1.0 / physical_scale).floor().clamp(1.0, 16.0) as usize;
    (wanted..=16)
        .take_while(|&scale| source[0].div_ceil(scale) > fit_width)
        .find(|&scale| {
            let side = DETAIL_TILE_SIDE * scale;
            // Reserve even for the worst alignment as a pan crosses grid lines.
            // This keeps the working set and selected level stable during a drag.
            let cols = width
                .saturating_add(side - 1)
                .div_ceil(side)
                .min(source[0].div_ceil(side));
            let rows = height
                .saturating_add(side - 1)
                .div_ceil(side)
                .min(source[1].div_ceil(side));
            cols * rows <= TEXTURE_LIMIT
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intermediate_scale_tracks_display_sampling_and_fit_resolution() {
        let source = [8_640, 5_760];
        let level =
            |scale, width, height| target_scale(source, 2_160, scale, (0, 0, width, height));
        assert_eq!(level(0.22, 6_700, 4_400), None);
        assert_eq!(level(0.26, 6_700, 4_400), Some(3));
        assert_eq!(level(0.30, 7_000, 5_700), Some(3));
        assert_eq!(level(0.40, 4_300, 3_800), Some(2));
        assert_eq!(level(0.55, 2_900, 2_400), Some(1));
        assert_eq!(level(0.55, 3_200, 2_600), Some(2));
        assert_eq!(level(1.0, 2_800, 2_100), Some(1));
    }

    #[test]
    fn largest_i_pad_uses_a_level_that_can_reside_across_the_pan() {
        let source = [8_640, 5_760];
        let window = (1_143, 710, 5_400, 4_000);
        assert_eq!(target_scale(source, 2160, 0.51, window), Some(2));
        let plan = Plan::new(window, source, 2);
        assert!(plan.visible.len() <= TEXTURE_LIMIT);
        assert!(plan.keys().count() <= TEXTURE_LIMIT);
    }

    #[test]
    fn aligned_visible_tiles_survive_small_pans_and_prefetch_the_next_column() {
        let source = [8640, 5760];
        let original = Plan::new((2050, 2100, 1100, 800), source, 2);
        let nudged = Plan::new((2090, 2100, 1100, 800), source, 2);
        let next = Plan::new((3000, 2100, 1400, 800), source, 2);
        assert_eq!(original.visible, nudged.visible);
        assert!(next
            .visible
            .iter()
            .all(|key| original.keys().any(|old| old == key)));
        assert!(next.visible.iter().any(|key| original.ahead.contains(key)));
    }

    #[test]
    fn forward_and_reverse_pans_prioritize_newly_exposed_tiles_without_changing_the_ring() {
        let source = [8640, 5760];
        let window = (2050, 2050, 3040, 2020);
        let stationary = Plan::new(window, source, 1);
        for (direction, x) in [
            (PanDirection::Right, window.0 + 512),
            (PanDirection::Left, window.0 - 512),
        ] {
            let destination = Plan::new((x, window.1, window.2, window.3), source, 1);
            let exposed: Vec<_> = destination
                .visible
                .iter()
                .filter(|key| !stationary.visible.contains(key))
                .collect();
            assert_eq!(exposed.len(), 4);
            let mut biased = Plan::new(window, source, 1);
            biased.prioritize_pan(window, Some(direction));
            assert!(biased.same_keys(&stationary));
            let overlap = |plan: &Plan| {
                plan.ahead
                    .iter()
                    .take(4)
                    .filter(|key| exposed.contains(key))
                    .count()
            };
            assert_eq!(overlap(&stationary), 0);
            assert_eq!(overlap(&biased), 4);
        }
    }

    #[test]
    fn direction_changes_on_a_reversal_and_resets_on_zoom() {
        let mut pan = Pan::default();
        assert!(!pan.update((1200, 900, 1000, 800), 1));
        assert!(!pan.update((1209, 900, 1000, 800), 1));
        assert!(pan.update((1221, 900, 1000, 800), 1));
        assert!(pan.direction == Some(PanDirection::Right));
        assert!(pan.update((1200, 901, 1000, 799), 1));
        assert!(pan.direction == Some(PanDirection::Left));
        assert!(pan.update((1100, 850, 1200, 900), 2));
        assert!(pan.direction.is_none());
    }

    #[test]
    fn cache_trim_keeps_the_current_plan_and_eight_recent_tiles() {
        let ctx = egui::Context::default();
        let source = [8640, 5760];
        let plan = Plan::new((2050, 2100, 1100, 800), source, 2);
        let active: Vec<_> = plan.keys().copied().collect();
        let previous = Plan::new((600, 600, 1500, 1000), source, 1);
        let warm: Vec<_> = previous.keys().copied().collect();
        let textures = warm
            .iter()
            .chain(&active)
            .map(|&key| CachedTile {
                key,
                texture: upload(&ctx, None, "tile", [1, 1], &[0, 0, 0, 255]),
            })
            .collect();
        let mut tiles = Tiles {
            textures,
            desired: plan,
            ..Tiles::default()
        };
        tiles.trim_recent();
        let kept: Vec<_> = tiles.textures.iter().map(|tile| tile.key).collect();
        assert!(kept.ends_with(&active));
        assert_eq!(kept.len(), active.len() + RECENT_LIMIT);
        assert_eq!(&kept[..RECENT_LIMIT], &warm[warm.len() - RECENT_LIMIT..]);
    }

    #[test]
    fn edge_tiles_are_clipped_and_prioritized_before_prefetch() {
        let plan = Plan::new((8300, 5560, 340, 200), [8640, 5760], 2);
        assert_eq!(plan.visible.len(), 1);
        assert_eq!(plan.visible[0].window, (8192, 5120, 448, 640));
        assert_eq!(plan.keys().next(), plan.visible.first());
    }
}
