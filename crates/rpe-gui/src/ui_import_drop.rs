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
        || app.catalog_flow.request.is_some()
        || app.overlays.integrity.is_some()
        || app.overlays.hide_folder_prompt.is_some()
    {
        return;
    }
    let (hover, paths) = ctx.input(|i| {
        (
            !i.raw.hovered_files.is_empty(),
            i.raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>(),
        )
    });
    if hover {
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, key()));
        let rect = ctx.content_rect().shrink(8.);
        let radius = v2::rounding(ctx, 16);
        painter.rect_filled(rect, radius, egui::Color32::from_black_alpha(174));
        painter.rect_stroke(
            rect,
            radius,
            (2., egui::Color32::WHITE),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop to review photos for import",
            egui::FontId::proportional(19.),
            egui::Color32::WHITE,
        );
    }
    if paths.is_empty() {
        return;
    }
    app.open_import_overlay();
    let Some(ov) = app.import_flow.overlay.as_mut() else {
        return;
    };
    v2_glass::close(ctx);
    reset(ctx);
    if paths.len() == 1 && paths[0].is_dir() && paths[0].to_str().is_some() {
        ov.dir = paths[0].display().to_string();
        crate::import_flow::scan_into(&app.session.catalog, ov);
    } else {
        ov.dir.clear();
        ctx.data_mut(|d| d.insert_temp(key(), paths));
        rescan(ctx, &app.session.catalog, ov);
    }
}

pub(super) fn rescan(ctx: &Context, catalog: &Catalog, ov: &mut ImportOverlay) -> bool {
    let Some(paths) = ctx.data(|d| d.get_temp::<Vec<PathBuf>>(key())) else {
        return false;
    };
    ov.gallery.reset_source();
    ov.rows.clear();
    ov.error = None;
    ov.scanned = true;
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        // scan_dir also accepts individual files. Reuse the catalog's format
        // and duplicate policy and keep overlapping folder/file drops unique.
        match rpe_catalog::scan_dir(catalog, &path, ov.recursive) {
            Ok(candidates) => {
                for photo in candidates {
                    if seen.insert(photo.path.clone()) {
                        let checked = !photo.already_imported;
                        ov.rows.push((photo, checked));
                    }
                }
            }
            Err(e) => {
                ov.error = Some(e.to_string());
                ov.rows.clear();
                break;
            }
        }
    }
    true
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
        let overlay = app.import_flow.overlay.as_mut().unwrap();
        assert_eq!(overlay.rows.len(), 2);
        assert!(overlay.rows.iter().all(|(_, checked)| *checked));
        overlay.recursive = false;
        assert!(rescan(&ctx, &app.session.catalog, overlay));
        assert_eq!(overlay.rows.len(), 1);
        assert_eq!(overlay.rows[0].0.path, photo);
        assert!(!app.import_flow.importer.is_busy());
        assert!(app.assets.is_empty());
    }
}
