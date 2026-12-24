//! The keyboard position in the Gallery and the Photos lens (#602): where it
//! is, what it looks like, and how it agrees with the focused tile.
use super::*;
use egui::{Color32, Context, Id, Rect, Response, Stroke, StrokeKind, Ui};

#[derive(Default)]
pub(crate) struct Grid {
    /// The sections last on screen, to find the nearest surviving photo.
    pub(super) shown: Vec<(String, Vec<AssetId>)>,
    /// Scroll the cursor into view on the next draw.
    pub(super) reveal: bool,
    /// The cursor's row and the column count on the last draw.
    pub(super) row: usize,
    pub(super) cols: usize,
    /// Tile rows that fit in the viewport, for Page Up and Page Down.
    pub(super) page: usize,
    /// The tile that holds keyboard focus, or last asked for it.
    pub(super) focus: Option<Id>,
    /// The photo whose tile should take focus when it is next drawn.
    pub(super) want_focus: Option<AssetId>,
    /// A photo was shown since the gallery was last drawn.
    pub(super) in_photo: bool,
    /// The pass that last drew the Photos lens.
    pub(super) strip_pass: Option<u64>,
}

impl Grid {
    pub(super) fn strip_shown(&self, ctx: &Context) -> bool {
        self.strip_pass
            .is_some_and(|pass| pass + 1 >= ctx.cumulative_pass_nr())
    }

    /// Whether the keyboard is free for grid keys: nothing is focused, or one
    /// of the photo tiles is.
    pub(super) fn owns_keys(&self, ctx: &Context) -> bool {
        ctx.memory(|m| m.focused())
            .is_none_or(|id| Some(id) == self.focus)
    }

    pub(super) fn on_tile(&self, ctx: &Context) -> bool {
        self.focus.is_some() && ctx.memory(|m| m.focused()) == self.focus
    }
}

/// Whether the New UI has drawn its photos, so there is a cursor to see.
/// Classic UI has none, and switching interfaces resets this.
fn in_use(app: &RpeApp) -> bool {
    !app.review.grid.shown.is_empty()
}

/// The gallery's cursor photo, unless a filter or an overview hides it.
pub(crate) fn visible(app: &RpeApp) -> Option<AssetId> {
    let id = app.session.cursor()?;
    let asset = app.asset(id)?;
    let browse = &app.browse;
    let shown = in_use(app)
        && !marks_blocked(app)
        && browse.library_filter().is_none_or(|f| f.matches(asset))
        && browse.cull_filter().matches(asset);
    shown.then_some(id)
}

/// The photo that Properties, Tags and Copy edits describe.
pub(crate) fn photo(app: &RpeApp) -> Option<AssetId> {
    app.session.active_id().or_else(|| visible(app))
}

/// Show a photo without selecting it.
pub(crate) fn show(app: &mut RpeApp, id: AssetId) {
    app.session.set_cursor(Some(id));
    app.session.set_primary(Some(id));
}

/// Go from the open photo to another. A lone selected photo is just the one
/// being looked at, so the selection goes along. Any other selection stays.
pub(crate) fn switch(app: &mut RpeApp, id: AssetId) {
    let only = app.session.active_id().map(|id| vec![id]);
    if only.is_some_and(|only| app.session.selection() == only) {
        app.session.select_single(id);
    } else if in_use(app) {
        show(app, id);
    } else {
        app.session.set_active(id);
    }
}

/// The survivor closest to `gone` in the old order, looking ahead first.
pub(super) fn nearest(
    old: &[(String, Vec<AssetId>)],
    gone: AssetId,
    present: &std::collections::HashSet<AssetId>,
) -> Option<AssetId> {
    let flat: Vec<_> = old
        .iter()
        .flat_map(|(_, ids)| ids.iter().copied())
        .collect();
    let at = flat.iter().position(|&id| id == gone)?;
    let mut around = (1..flat.len()).flat_map(|d| {
        [
            flat.get(at + d),
            at.checked_sub(d).and_then(|i| flat.get(i)),
        ]
    });
    around.find_map(|id| id.copied().filter(|id| present.contains(id)))
}

/// A filter, sort or grouping change in the New UI gallery: hidden photos
/// leave the selection, and nothing new becomes selected. The cursor moves to
/// the nearest survivor when the gallery next draws.
pub(crate) fn refilter(app: &mut RpeApp, visible: &[AssetId]) -> bool {
    if app.session.module() != Module::Library || !in_use(app) {
        return false;
    }
    let visible: std::collections::HashSet<_> = visible.iter().copied().collect();
    let selection = app.session.selection();
    if selection.iter().any(|id| !visible.contains(id)) {
        let kept: Vec<_> = selection
            .iter()
            .copied()
            .filter(|id| visible.contains(id))
            .collect();
        // The gallery finds the nearest survivor for a hidden cursor itself.
        let cursor = app.session.cursor();
        app.session.select(kept);
        app.session.set_cursor(cursor);
    }
    app.review.grid.reveal = true;
    true
}

/// Removed photos leave the selection and the cursor takes the nearest
/// survivor. A photo on screen that was removed gives way to that one.
pub(crate) fn removed(app: &mut RpeApp, visible: &[AssetId]) -> bool {
    if !in_use(app) {
        return false;
    }
    let present: std::collections::HashSet<_> = visible.iter().copied().collect();
    let cursor = app.session.cursor().and_then(|id| {
        if present.contains(&id) {
            Some(id)
        } else {
            nearest(&app.review.grid.shown, id, &present).or_else(|| visible.first().copied())
        }
    });
    let shown = app.session.active_id().filter(|id| present.contains(id));
    let kept: Vec<_> = app
        .session
        .selection()
        .iter()
        .copied()
        .filter(|id| present.contains(id))
        .collect();
    app.session.select(kept);
    app.session.set_cursor(cursor);
    if app.session.module() == Module::Develop {
        let next = shown.or(cursor).or_else(|| visible.first().copied());
        app.session.set_primary(next);
    }
    app.review.grid.reveal = true;
    true
}

/// Keyboard focus and the cursor are one position: Tab or a screen reader
/// moving focus moves the cursor, and a moved cursor takes focus with it.
pub(super) fn sync_focus(app: &mut RpeApp, ui: &Ui, response: &Response, id: AssetId) {
    let grid = &mut app.review.grid;
    let pressed = ui.input(|i| i.pointer.any_pressed());
    if pressed {
        grid.want_focus = None;
    }
    if grid.want_focus == Some(id) {
        grid.want_focus = None;
        grid.focus = Some(response.id);
        response.request_focus();
    } else if response.has_focus() && grid.focus != Some(response.id) {
        grid.focus = Some(response.id);
        app.session.set_cursor(Some(id));
    }
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
}

/// A click on a photo. With Ctrl or Cmd and Shift it adds or removes a run.
pub(super) fn clicked(app: &mut RpeApp, ui: &Ui, id: AssetId, order: &[AssetId], open: bool) {
    let shown = app.session.active_id();
    if ui.input(|i| i.modifiers.command && i.modifiers.shift) {
        app.session.extend_range(order, id);
    } else {
        app.on_thumb_click(ui, id, order, open);
    }
    // Deselecting everything does not close the open photo.
    if app.session.module() == Module::Develop && app.session.active_id().is_none() {
        app.session.set_primary(shown);
    }
}

/// Outline the open photo in the Photos lens when it is neither selected nor
/// at the cursor. Returns the words for a screen reader.
pub(super) fn open_mark(app: &RpeApp, ui: &Ui, rect: Rect, id: AssetId) -> &'static str {
    let session = &app.session;
    if session.module() != Module::Develop || session.active_id() != Some(id) {
        return "";
    }
    if session.is_selected(id) || session.cursor() == Some(id) {
        return ", open";
    }
    let ink = Color32::from_gray(if crate::v2::light(ui.ctx()) { 95 } else { 150 });
    let stroke = Stroke::new(1., ink);
    ui.painter_at(rect)
        .rect_stroke(rect.shrink(1.), 9, stroke, StrokeKind::Inside);
    ", open"
}

/// Selected photos are filled. The cursor is an outline with no fill.
pub(crate) fn marks(ui: &Ui, rect: Rect, selection: f32, hover: f32, cursor: bool) {
    let light = crate::v2::light(ui.ctx());
    let paint = ui.painter_at(rect);
    if hover > 0. {
        let tone = if light {
            Color32::from_black_alpha((hover * 14.) as u8)
        } else {
            Color32::from_white_alpha((hover * 14.) as u8)
        };
        paint.rect_filled(rect, 9, tone);
    }
    if selection > 0. {
        paint.rect_filled(rect, 9, selected_fill(light).gamma_multiply(selection));
    }
    if cursor {
        paint.rect_stroke(
            rect.shrink(1.),
            9,
            Stroke::new(2., cursor_ink(light)),
            StrokeKind::Inside,
        );
    }
}

fn selected_fill(light: bool) -> Color32 {
    if light {
        Color32::from_gray(190)
    } else {
        Color32::from_gray(70)
    }
}

fn cursor_ink(light: bool) -> Color32 {
    if light {
        Color32::from_gray(20)
    } else {
        Color32::WHITE
    }
}
#[cfg(test)]
#[path = "v2_library_cursor_tests.rs"]
mod tests;
