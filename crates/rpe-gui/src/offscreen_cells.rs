//! Skips drawing the Classic grid and filmstrip cells that are far off screen.
//!
//! Both lists lay out every photo in view order, and building a full cell
//! (label, menu, image button) for each of 10,000 photos took over 100 ms a
//! frame (#529). A skipped cell only reserves the space it took when it was
//! last drawn, so scrolling and the scrollbar behave as if it were there.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{Rect, Ui, Vec2};
use rpe_catalog::AssetId;

/// What each Library grid cell asks for.
pub(crate) const GRID_CELL: Vec2 = egui::vec2(210.0, 200.0);

/// What a list needs to know about a cell it just drew.
pub(crate) struct Drawn {
    pub size: Vec2,
    /// Has keyboard focus or an open menu, so it must keep being drawn.
    pub busy: bool,
}

#[derive(Default)]
pub(crate) struct OffscreenCells {
    /// Size of each cell when it was last drawn.
    sizes: HashMap<AssetId, Vec2>,
    /// The size to assume for a cell that was never drawn.
    typical: Option<Vec2>,
    /// The cell size the list asks for. Remembered sizes are void when it changes.
    slot: Vec2,
    busy: Option<AssetId>,
    /// Cells drawn in the current frame.
    #[cfg(test)]
    pub drawn: usize,
    #[cfg(test)]
    pub draw_all: bool,
}

impl OffscreenCells {
    /// The state of the list called `name`, whose cells ask for `slot`.
    pub(crate) fn begin(ctx: &egui::Context, name: &str, slot: Vec2) -> Arc<Mutex<Self>> {
        let id = egui::Id::new(("offscreen cells", name));
        let shared = ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Self>>>(id).clone());
        if let Ok(mut cells) = shared.lock() {
            if cells.slot != slot {
                cells.slot = slot;
                cells.sizes.clear();
                cells.typical = None;
            }
            #[cfg(test)]
            {
                cells.drawn = 0;
            }
        }
        shared
    }

    #[cfg(test)]
    fn begin_for_test(ctx: &egui::Context, name: &str) -> Arc<Mutex<Self>> {
        let id = egui::Id::new(("offscreen cells", name));
        ctx.data(|d| d.get_temp(id)).unwrap_or_default()
    }

    /// Reserve the space of `ids[index]` and return true if it can be skipped.
    /// Cells within a screen of the view are always drawn, and so are the busy
    /// one and its neighbours, so that Tab can move on from it.
    pub(crate) fn skip(&mut self, ui: &mut Ui, ids: &[AssetId], index: usize) -> bool {
        #[cfg(test)]
        if self.draw_all {
            return false;
        }
        let near = index.saturating_sub(1)..ids.len().min(index + 2);
        if self.busy.is_some_and(|busy| ids[near].contains(&busy)) {
            return false;
        }
        let id = ids[index];
        let size = self.sizes.get(&id).copied();
        let size = size.or(self.typical).unwrap_or(self.slot);
        let clip = ui.clip_rect();
        let near_view = clip.expand2(clip.size().max(self.slot * 2.0));
        // Where the cell goes if it stays in this row; the margin above covers
        // the one that wraps to the next.
        if near_view.intersects(Rect::from_min_size(ui.cursor().min, size)) {
            return false;
        }
        // Wrap when a drawn cell would. It asks for a whole slot.
        let wraps = ui.layout().main_wrap()
            && ui.available_size_before_wrap().x < self.slot.x
            && ui.max_rect().left() < ui.cursor().left();
        if wraps {
            ui.end_row();
        }
        ui.advance_cursor_after_rect(Rect::from_min_size(ui.cursor().min, size));
        ui.skip_ahead_auto_ids(1);
        true
    }

    pub(crate) fn drew(&mut self, id: AssetId, cell: Drawn) {
        self.typical.get_or_insert(cell.size);
        self.sizes.insert(id, cell.size);
        if cell.busy {
            self.busy = Some(id);
        } else if self.busy == Some(id) {
            self.busy = None;
        }
        #[cfg(test)]
        {
            self.drawn += 1;
        }
    }
}

#[cfg(test)]
#[path = "offscreen_cells_tests.rs"]
mod tests;
