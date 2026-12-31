//! What a photo tile may show (#528, `documentation/edit-fidelity.md`).
//!
//! Gallery, Photos and the Classic grid and filmstrip all resolve their image
//! here, so an edited photo can never be represented by its camera image on one
//! surface and by its edits on another.

use egui::{TextureHandle, Ui};
use rpe_catalog::AssetId;

use crate::thumbs::ThumbKey;
use crate::ui_versions::thumbs::{edited, Size};
use crate::RpeApp;

/// Shown, never substituted, when an edited photo cannot be rendered.
pub(crate) const UNAVAILABLE: &str = "Edited preview unavailable";

pub(crate) enum Tile {
    Image(TextureHandle),
    Loading,
    /// Decode or render finished and produced nothing.
    Unavailable {
        edited: bool,
    },
}

/// Whether the photo's file is known to be gone.
pub(crate) fn gone(ui: &Ui, app: &mut RpeApp, id: AssetId, on_screen: bool) -> bool {
    // The worker may have already moved this file while its tile is still
    // present. Let the deletion outcome explain the move.
    if app.overlays.deletion.is_pending(id) {
        return false;
    }
    let asset = app.assets.get(id);
    asset.is_some_and(|a| app.thumbs.presence.gone(ui.ctx(), a, on_screen))
}

/// `enqueue` is the caller's visibility: an off-screen tile shows what is
/// already cached and asks for nothing.
pub(crate) fn tile(ui: &Ui, app: &mut RpeApp, id: AssetId, enqueue: bool) -> Tile {
    let Some(asset) = app.assets.get(id) else {
        return Tile::Loading;
    };
    if asset.is_edited() {
        return match edited(ui, app, asset, Size::Tile, enqueue) {
            Some(Some(texture)) => Tile::Image(texture),
            Some(None) => Tile::Unavailable { edited: true },
            None => Tile::Loading,
        };
    }
    let key = ThumbKey::asset(asset);
    match app.thumbs.lookup(key, enqueue) {
        (Some(texture), _) => Tile::Image(texture),
        (None, true) => Tile::Loading,
        (None, false) => Tile::Unavailable { edited: false },
    }
}
