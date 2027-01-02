//! The app's own controls that an agent may use, and scrolling the grid.
use super::*;
use crate::keymap::{InputContext, Keymap};
use crate::keymap_grid::unowned;
use egui::{Context, Id, Ui};

const NO_PHOTO: &str = "No photo is open";

/// A command from an agent, and the frame that carries it out. It takes the
/// same path as its key press.
#[derive(Clone, Copy)]
struct Queued(Action, u64);

fn queued() -> Id {
    Id::new("agent command")
}

/// Leaves out everything that deletes, imports, sends or starts a mode the user
/// has to finish.
fn command(name: &str) -> Option<Action> {
    Some(match name {
        "before_after" => Action::ToggleBeforeAfter,
        "zoom_in" => Action::ZoomIn,
        "zoom_out" => Action::ZoomOut,
        "zoom_toggle" => Action::ToggleZoom,
        "fullscreen" => Action::ToggleFullscreen,
        "clipping_warnings" => Action::ClipToggle,
        "undo" => Action::Undo,
        "redo" => Action::Redo,
        "back" => Action::Back,
        "forward" => Action::Forward,
        "select_all" => Action::SelectAll,
        "copy_edits" => Action::CopyEdits,
        "paste_edits" => Action::PasteEdits,
        "rotate_left" => Action::RotateLeft,
        "rotate_right" => Action::RotateRight,
        "mirror_horizontal" => Action::MirrorHorizontal,
        "mirror_vertical" => Action::MirrorVertical,
        _ => return None,
    })
}

pub(super) fn run(app: &RpeApp, ctx: &Context, name: &str) -> Result<(), String> {
    let action = command(name).ok_or("The app has no such command")?;
    let photo = app.session.module() == Module::Develop && app.session.active_id().is_some();
    let done = match action {
        Action::Undo | Action::Redo => {
            let can = if photo {
                crate::timeline::available(app)
            } else {
                let can = v2_library::gallery_actions(app);
                [can[0], can[1]]
            };
            if !can[usize::from(action == Action::Redo)] {
                return Err(format!("There is nothing to {name}"));
            }
            Ok(())
        }
        Action::CopyEdits | Action::PasteEdits if !v2::enabled(ctx) => {
            Err("That works only in New UI")
        }
        Action::CopyEdits | Action::PasteEdits if v2_library::cursor::photo(app).is_none() => {
            Err(NO_PHOTO)
        }
        Action::Back
        | Action::Forward
        | Action::SelectAll
        | Action::CopyEdits
        | Action::PasteEdits => Ok(()),
        _ if photo => Ok(()),
        _ => Err(NO_PHOTO),
    };
    done?;
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(queued(), Queued(action, frame)));
    Ok(())
}

/// The keys pressed in this frame and an agent's command.
pub(crate) fn actions(map: &Keymap, context: InputContext, ctx: &Context) -> Vec<Action> {
    let mut out = unowned(map, context, ctx);
    let frame = ctx.cumulative_frame_nr();
    let asked = ctx.data(|d| d.get_temp::<Queued>(queued()));
    if let Some(Queued(action, _)) = asked.filter(|q| q.1 == frame) {
        // App actions reach both of the driver's loops, as their keys do.
        if context != InputContext::App || action.default_context() == InputContext::App {
            out.push(action);
        }
    }
    out
}

pub(super) fn scroll(app: &RpeApp, ctx: &Context, screens: i32) -> Result<(), String> {
    if !v2::enabled(ctx) {
        return Err("Scrolling works only in New UI".into());
    }
    if app.session.module() != Module::Library {
        return Err("A photo is open. Go to the grid first".into());
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("agent scroll"), screens));
    Ok(())
}

/// Move a grid of this height by what an agent asked for, once.
pub(crate) fn scrolled(ui: &Ui, viewport: egui::Rect, height: f32) {
    let asked = ui.data_mut(|d| d.remove_temp::<i32>(Id::new("agent scroll")));
    if let Some(screens) = asked {
        // A strip of the old screen stays, to keep one's place.
        let by = screens as f32 * viewport.height() * 0.85;
        let end = (height - viewport.height()).max(0.);
        let to = (viewport.top() + by).clamp(0., end);
        ui.scroll_with_delta(egui::vec2(0., viewport.top() - to));
        ui.ctx().request_repaint();
    }
}

fn seen() -> Id {
    Id::new("agent sees")
}

/// Note the photos the grid is drawing.
pub(crate) fn drawn(ui: &Ui, ids: impl Iterator<Item = AssetId>) {
    let ids: Vec<_> = ids.collect();
    let frame = ui.ctx().cumulative_frame_nr();
    ui.data_mut(|d| d.insert_temp(seen(), (frame, ids)));
}

/// The photos in the last frame's grid, if it drew one.
pub(super) fn on_screen(ctx: &Context) -> Vec<AssetId> {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<(u64, Vec<AssetId>)>(seen()))
        .filter(|seen| seen.0 + 1 >= frame)
        .map_or_else(Vec::new, |seen| seen.1)
}

#[cfg(test)]
#[path = "agent_commands_tests.rs"]
mod tests;
