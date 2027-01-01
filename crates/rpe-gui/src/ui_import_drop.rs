//! OS drops are discovery only. Import still requires explicit confirmation.
use super::*;
use egui::{Context, Id};

fn key() -> Id {
    Id::new("gallery import sources")
}
pub(super) fn reset(ctx: &Context) {
    super::gallery::plan::clear(ctx);
    super::tiles::clear(ctx);
    super::selection::reset(ctx);
    ctx.data_mut(|d| d.remove::<Vec<PathBuf>>(key()));
}

pub(crate) fn drop_files(app: &mut RpeApp, ctx: &Context) {
    if ctx.memory(|m| m.top_modal_layer().is_some())
        || app.overlays.settings.is_some()
        || app.overlays.delete_prompt.is_some()
        || app.overlays.asking_about_originals()
        || app.export_flow.dialog.is_some()
        || app.overlays.manage_tags.is_some()
        || app.support_flow.diagnostics_dialog.is_some()
        || app.support_flow.feedback.is_open()
        || app.catalog_flow.request.is_some()
        || app.overlays.integrity.is_some()
        || app.overlays.hide_folder_prompt.is_some()
    {
        return;
    }
    let drop = crate::file_drop::read(ctx);
    if crate::file_drop::import_hover(ctx) {
        crate::file_drop::paint_overlay(
            ctx,
            key(),
            ctx.content_rect().shrink(8.),
            16,
            "Drop to review photos for import",
        );
    }
    let paths = drop.paths;
    if paths.is_empty() {
        return;
    }
    app.open_import_overlay();
    if app.import_flow.overlay.is_none() {
        return;
    }
    v2_glass::close(ctx);
    reset(ctx);
    let ov = app.import_flow.overlay.as_mut().unwrap();
    ov.dir = if paths.len() == 1 {
        paths[0].display().to_string()
    } else {
        String::new()
    };
    ctx.data_mut(|d| d.insert_temp(key(), paths));
    app.import_flow.rescan(ctx, sources(ctx));
}

pub(super) fn sources(ctx: &Context) -> Option<Vec<PathBuf>> {
    ctx.data(|d| d.get_temp(key()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gallery_drop_merges_overlaps_and_waits_for_import() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("frame.arw");
        std::fs::write(&photo, [1]).unwrap();
        std::fs::write(dir.path().join("ignore.txt"), [2]).unwrap();
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("other.nef"), [3]).unwrap();
        let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
        let ctx = Context::default();
        let dropped_files = [photo.clone(), dir.path().to_owned()]
            .into_iter()
            .map(|path| egui::DroppedFile {
                path: Some(path),
                ..Default::default()
            })
            .collect();
        let _ = ctx.run_ui(
            egui::RawInput {
                dropped_files,
                ..Default::default()
            },
            |ui| drop_files(&mut app, ui.ctx()),
        );
        crate::smoke_helpers::pump_scan_until_done(&mut app, &ctx);
        let overlay = app.import_flow.overlay.as_mut().unwrap();
        assert_eq!(overlay.rows.len(), 2);
        assert!(overlay.rows.iter().all(|(_, checked)| *checked));
        overlay.recursive = false;
        app.import_flow.rescan(&ctx, sources(&ctx));
        crate::smoke_helpers::pump_scan_until_done(&mut app, &ctx);
        let overlay = app.import_flow.overlay.as_ref().unwrap();
        assert_eq!(overlay.rows.len(), 1);
        assert_eq!(overlay.rows[0].0.path, photo);
        assert!(!app.import_flow.importer.is_busy());
        assert!(app.assets.is_empty());
    }
}
