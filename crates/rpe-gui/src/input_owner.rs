//! Who owns the keyboard this frame (#527). Dialogs, popups and text fields
//! take their keys before the global shortcuts, and focus returns to where it
//! was when a dialog closes.
use super::*;
use egui::{Context, Id, Key};

#[derive(Clone, Copy, Default)]
struct Last {
    typing: bool,
    dialog: bool,
    home: Option<Id>,
}

fn key() -> Id {
    Id::new("keyboard owner")
}

fn last(ctx: &Context) -> Last {
    ctx.data(|d| d.get_temp(key())).unwrap_or_default()
}

pub(crate) fn dialog_open(app: &RpeApp, ctx: &Context) -> bool {
    app.import_flow.overlay.is_some() || dialog_open_except_import(app, ctx)
}

pub(crate) fn dialog_open_except_import(app: &RpeApp, ctx: &Context) -> bool {
    let o = &app.overlays;
    o.settings.is_some()
        || o.about
        || o.delete_prompt.is_some()
        || o.hide_folder_prompt.is_some()
        || o.manage_tags.is_some()
        || o.integrity.is_some()
        || app.export_flow.dialog.is_some()
        || app.catalog_flow.settings_open
        // Every modal dialog, including ones added later.
        || ctx.memory(|m| m.top_modal_layer()).is_some_and(|layer| {
            app.import_flow.overlay.is_none()
                || layer.id != crate::ui_import_overlay::classic_window_id()
        })
}

fn popup_open(ctx: &Context) -> bool {
    egui::Popup::is_any_open(ctx) || ctx.any_popup_open()
}

/// Whether global shortcuts must leave this frame's keys alone.
pub(crate) fn blocks_shortcuts(app: &mut RpeApp, ctx: &Context) -> bool {
    if dialog_open(app, ctx) {
        return true;
    }
    if !ctx.input(|i| i.key_pressed(Key::Escape)) {
        return false;
    }
    if popup_open(ctx) {
        return true;
    }
    // egui drops text focus on Escape before the app sees the key, so ask
    // what had it last frame. Inline rename editors close with their field.
    if last(ctx).typing {
        crate::v2::rename::cancel(ctx);
        crate::v2_develop::picker::cancel(ctx);
        crate::ui_masking_list::cancel_rename(app);
        return true;
    }
    false
}

/// Escape for a plain window: a popup or text field inside it goes first.
pub(crate) fn escape_dialog(ctx: &Context) -> bool {
    !popup_open(ctx)
        && !last(ctx).typing
        && !crate::v2_focus::foreign_modal(ctx)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
}

pub(crate) fn finish_frame(app: &RpeApp, ctx: &Context) {
    let mut state = last(ctx);
    let dialog = dialog_open(app, ctx);
    if !dialog && !popup_open(ctx) {
        match state.home.filter(|_| state.dialog) {
            Some(home) => ctx.memory_mut(|m| m.request_focus(home)),
            None => state.home = ctx.memory(|m| m.focused()),
        }
    }
    state.dialog = dialog;
    state.typing = ctx.text_edit_focused();
    ctx.data_mut(|d| d.insert_temp(key(), state));
}
