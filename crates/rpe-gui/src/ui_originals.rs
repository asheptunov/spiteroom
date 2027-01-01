//! Dialogs about original files: removing extracted bursts, and choosing
//! between identical copies while relinking.

use super::*;
use crate::originals_flow::TRASH;
use crate::ui_import_overlay::dialog::{choice, surface};

fn scroll(ctx: &egui::Context, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .max_height((ctx.content_rect().height() - 280.).clamp(60., 260.))
        .auto_shrink([false, true])
        .show(ui, body);
}

/// Offer to remove bursts whose frames all have their own DNGs. Escape, Close
/// and the default button all keep the originals.
pub(crate) fn bursts(app: &mut RpeApp, ctx: &egui::Context) {
    if let Some(status) = app.overlays.bursts.poll() {
        app.status = status;
    }
    // An import can finish while another dialog is open; ask once it closes.
    let waiting = app.overlays.delete_prompt.is_some()
        || app.overlays.deletion.is_busy()
        || app.overlays.rename.is_busy()
        || app.overlays.settings.is_some()
        || app.import_flow.overlay.is_some();
    if waiting || !app.overlays.bursts.is_open() {
        return;
    }
    let mut keep = false;
    let mut remove = false;
    let n = app.overlays.bursts.offered().len();
    let title = format!(
        "Delete {n} original burst{}?",
        if n == 1 { "" } else { "s" }
    );
    let closed = surface(ctx, &title, |ui| {
        ui.label("Every frame is in your catalog as a separate DNG file. You no longer need these camera files to edit the photos:");
        ui.add_space(5.);
        let mut bytes = 0;
        scroll(ctx, ui, |ui| {
            for burst in app.overlays.bursts.offered() {
                bytes += burst.identity.size();
                let size = fmt_bytes(burst.identity.size());
                ui.label(format!("{} ({size})", burst.path.display()));
            }
        });
        ui.add_space(5.);
        ui.label(format!("Moving the originals to the {TRASH} will free {} after the {TRASH} is emptied, which can happen automatically. You can restore the originals until then.", fmt_bytes(bytes)));
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            keep = ui.button("Keep originals").clicked();
            remove = destructive(ui, &format!("Move to {TRASH}"));
        });
    });
    if remove {
        app.status = "Checking the DNGs before moving the original bursts…".into();
        let trash = app.overlays.trash.clone();
        let catalog = &app.session.catalog;
        app.overlays.bursts.accept(catalog, ctx, trash);
    } else if keep || closed {
        app.overlays.bursts.decline();
    }
}

/// A button that deletes something, outlined in red in New UI.
pub(crate) fn destructive(ui: &mut egui::Ui, label: &str) -> bool {
    if !v2::enabled(ui.ctx()) {
        return ui.button(label).clicked();
    }
    let red = if v2::light(ui.ctx()) {
        egui::Color32::from_rgb(151, 20, 30)
    } else {
        egui::Color32::from_rgb(255, 119, 118)
    };
    let text = egui::RichText::new(label).color(red).strong();
    let button = ui.add(egui::Button::new(text).stroke(egui::Stroke::new(1., red)));
    if button.has_focus() {
        // The fixed outline hides the usual focus cue.
        let around = button.rect.expand(3.);
        let ring = egui::Stroke::new(2., ui.visuals().text_color());
        ui.painter()
            .rect_stroke(around, 6., ring, egui::StrokeKind::Outside);
    }
    button.clicked()
}

/// Ask which of several identical files a missing photo should use.
pub(crate) fn relink_choice(app: &mut RpeApp, ctx: &egui::Context) {
    if app.overlays.bursts.is_open() || app.catalog_flow.relink.is_some() {
        return;
    }
    let Some(pending) = app.overlays.relink_choices.first().cloned() else {
        return;
    };
    let asset = app.session.catalog.get(pending.target.id).ok().flatten();
    let Some(asset) = asset else {
        app.overlays.relink_choices.remove(0);
        return;
    };
    if !pending.target.matches(&asset) {
        app.overlays.relink_choices.remove(0);
        app.status = "The photo changed while this choice was open. Search again.".into();
        return;
    }
    let old = pending.target.path.clone();
    let mut chosen = None;
    let mut skip = false;
    let closed = choice(ctx, "Choose the original", |ui| {
        ui.label(format!(
            "{} is in more than one place. The files are identical. Select the file to use for this photo.",
            asset.filename
        ));
        crate::v2::note(ui, format!("Last location: {}", old.display()));
        ui.add_space(5.);
        scroll(ctx, ui, |ui| {
            for path in &pending.paths {
                if ui.button(path.display().to_string()).clicked() {
                    chosen = Some(path.clone());
                }
            }
        });
        ui.add_space(14.);
        skip = ui.button("Skip this photo").clicked();
    });
    if let Some(path) = chosen {
        app.resolve_relink(&pending.target, &path);
    } else if closed {
        app.overlays.relink_choices.clear();
    } else if skip {
        app.overlays.relink_choices.remove(0);
    }
}
