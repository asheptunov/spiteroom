//! New UI comparison controller. A and B can be unrelated saved edits,
//! or the editor's live reference and working render.
use super::*;
use egui::{Context, Id, Rect, TextureHandle, Ui, Vec2};
use ComparisonShell::{Single, Split, Wipe};
#[path = "comparison_canvas.rs"]
mod canvas;
#[path = "comparison_editor.rs"]
mod editor;
pub(crate) use editor::align;
pub(crate) use editor::{editor, Reference};

pub(crate) struct Side {
    pub(crate) label: String,
    pub(crate) full: Vec2,
    pub(crate) texture: Option<TextureHandle>,
    pub(crate) error: Option<String>,
}

impl Side {
    pub(crate) fn preview(
        asset: &Asset,
        label: String,
        image: Option<Option<TextureHandle>>,
        unavailable: &str,
    ) -> Self {
        let error = matches!(image, Some(None)).then(|| unavailable.to_owned());
        let texture = image.flatten();
        let full = texture
            .as_ref()
            .map_or_else(|| asset_preview_full_size(asset), TextureHandle::size_vec2);
        Self {
            label,
            full,
            texture,
            error,
        }
    }
}

pub(crate) fn selector(
    ui: &mut Ui,
    current: ComparisonShell,
    blocked: Option<&'static str>,
) -> Option<ComparisonShell> {
    v2::explained(
        ui,
        ui.id().with("compare"),
        current,
        &[(Single, "Overlay"), (Wipe, "Wipe"), (Split, "Split")],
        |choice| match choice {
            Single => (
                "Click the photo or select Overlay again to switch images.",
                true,
            ),
            Wipe => (
                blocked.unwrap_or("Drag the divider to reveal either image."),
                blocked.is_none(),
            ),
            Split => (
                "Show both images side by side or stacked in a tall window.",
                true,
            ),
        },
    )
}

pub(crate) fn mode(ctx: &Context, id: Id) -> BeforeAfter {
    ctx.data(|d| d.get_temp(id)).unwrap_or(BeforeAfter {
        shell: Split,
        ..Default::default()
    })
}

pub(crate) fn set_mode(ctx: &Context, id: Id, shell: ComparisonShell) {
    let mut compare = mode(ctx, id);
    compare.set_shell(shell);
    ctx.data_mut(|d| d.insert_temp(id, compare));
    ctx.request_repaint();
}

fn wipe_reason(sides: &[Side; 2]) -> Option<&'static str> {
    let [a, b] = sides
        .each_ref()
        .map(|s| s.texture.as_ref().map(TextureHandle::size_vec2));
    if let (Some(a), Some(b)) = (a, b) {
        // Allow rounding to a whole pixel in each downsampled preview.
        let ratio = |x: Vec2| x / x.max_elem();
        ((ratio(a) - ratio(b)).abs().max_elem() > 0.5 / a.max_elem() + 0.5 / b.max_elem())
            .then_some("Wipe needs two photos with the same proportions.")
    } else {
        Some("Wipe needs both previews.")
    }
}

/// Read-only pairs own a view independent of the editor. Let callers open
/// a selected side without taking over Overlay's click-to-switch gesture.
pub(crate) fn pair(
    app: &RpeApp,
    ui: &mut Ui,
    id: Id,
    sides: [Side; 2],
    aligned: bool,
) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let mut compare = mode(&ctx, id);
    let mut zoom = ctx
        .data(|d| d.get_temp::<zoom::PreviewZoom>(id.with("zoom")))
        .unwrap_or_default();
    let blocked = if aligned { None } else { wipe_reason(&sides) };
    if compare.shell == Wipe && blocked.is_some() && sides.iter().all(|s| s.texture.is_some()) {
        compare.set_shell(Split);
    }
    let clicked = selector(ui, compare.shell, blocked);
    if let Some(reason) = blocked {
        v2::note(ui, reason);
    }
    let keymap = &app.settings_flow.keymap;
    let keys = !ctx.text_edit_focused()
        && !crate::input_owner::dialog_open(app, &ctx)
        && !popup_owns_gesture(&ctx);
    compare.holding_before =
        keys && ctx.input(|i| keymap.action_active(InputContext::Develop, i, Action::HoldBefore));
    if keys {
        for action in crate::keymap_grid::asked(keymap, InputContext::Develop, &ctx) {
            match action {
                Action::ToggleBeforeAfter if compare.shell == Single => {
                    compare.toggled_before ^= true
                }
                Action::ZoomIn => zoom.zoom_by(zoom::KEY_STEP, None),
                Action::ZoomOut => zoom.zoom_by(1. / zoom::KEY_STEP, None),
                Action::ToggleZoom if ctx.memory(|m| m.focused().is_none()) => zoom.toggle(None),
                _ => {}
            }
        }
    }
    let interaction = if aligned {
        canvas::Interaction::ReadOnly
    } else {
        canvas::Interaction::Gallery
    };
    let view = canvas::show(
        ui,
        &sides,
        &mut compare,
        &mut zoom,
        keymap,
        interaction,
        app.settings_flow.settings.scroll_reverse.moving,
    );
    ctx.data_mut(|d| {
        d.insert_temp(id, compare);
        d.insert_temp(id.with("zoom"), zoom);
    });
    // Mode determines recipes. Defer the new layout until the caller has
    // supplied the matching pair on the next frame.
    if let Some(shell) = clicked {
        if shell == Single && compare.shell == Single {
            compare.toggled_before ^= true;
            ctx.data_mut(|d| d.insert_temp(id, compare));
        }
        set_mode(&ctx, id, shell);
    }
    view.clicked
}

#[cfg(test)]
#[path = "comparison_tests.rs"]
mod tests;
