//! Background probe for the import plan, independent of thumbnail decoding.
use super::*;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};
type Probe = (PathBuf, Option<(PathBuf, usize)>);
#[derive(Clone)]
struct Plan {
    key: egui::Id,
    rows: Arc<Mutex<Vec<Probe>>>,
}
fn key() -> egui::Id {
    egui::Id::new("import folder plan")
}
pub(crate) fn clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Plan>(key()));
}
#[derive(Default)]
pub(super) struct Summary {
    pub dates: BTreeSet<PathBuf>,
    pub bursts: usize,
    pub missing: usize,
    pub pending: usize,
}
pub(super) fn selected(ui: &egui::Ui, ov: &ImportOverlay) -> Summary {
    let dates = ov.copy && ov.dated;
    let id = egui::Id::new((
        dates,
        &ov.dir,
        ov.recursive,
        ov.rows.len(),
        ov.rows.first().map(|r| &r.0.path),
        ov.rows.last().map(|r| &r.0.path),
    ));
    let plan = ui
        .data(|d| d.get_temp::<Plan>(key()))
        .filter(|p| p.key == id)
        .unwrap_or_else(|| {
            let plan = Plan {
                key: id,
                rows: Default::default(),
            };
            let out = Arc::downgrade(&plan.rows);
            let paths: Vec<_> = ov.rows.iter().map(|(c, _)| c.path.clone()).collect();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                for (i, path) in paths.into_iter().enumerate() {
                    if out.strong_count() == 0 {
                        break;
                    }
                    let result = std::panic::catch_unwind(|| {
                        let n = rpe_core::frame_count(&path).ok()?;
                        if !dates {
                            return Some((PathBuf::new(), n));
                        }
                        let meta = rpe_core::probe_frame(&path, 0).ok()?;
                        Some((
                            rpe_catalog::import::dated_subdir(meta.captured_at.as_deref(), &path),
                            n,
                        ))
                    })
                    .ok()
                    .flatten();
                    let Some(rows) = out.upgrade() else {
                        break;
                    };
                    if let Ok(mut rows) = rows.lock() {
                        rows.push((path, result));
                    }
                    if i % 16 == 0 {
                        ctx.request_repaint();
                    }
                }
                ctx.request_repaint();
            });
            ui.data_mut(|d| d.insert_temp(key(), plan.clone()));
            plan
        });
    let mut summary = Summary::default();
    let rows = plan.rows.lock().unwrap();
    for (i, (c, checked)) in ov.rows.iter().enumerate() {
        if !checked {
            continue;
        }
        match rows.get(i) {
            Some((path, Some((dir, n)))) if path == &c.path => {
                if *n > 1 {
                    summary.bursts += 1;
                    if ov.rolls == rpe_catalog::RollPolicy::Skip {
                        continue;
                    }
                }
                summary.dates.insert(dir.clone());
            }
            Some(_) => summary.missing += 1,
            None => summary.pending += 1,
        }
    }
    summary
}

pub(super) fn folders(ui: &mut egui::Ui, ov: &ImportOverlay) {
    let summary = selected(ui, ov);
    let mut year = None;
    for path in &summary.dates {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if year != Some(parent) {
                ui.label(format!("    {}", parent.display()));
                year = Some(parent);
            }
        }
        ui.label(format!(
            "        {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    if summary.pending > 0 {
        ui.weak(format!("Reading dates for {} photos…", summary.pending));
    }
    if summary.missing > 0 {
        ui.weak(format!("Dates unavailable for {} files", summary.missing));
    }
}
pub(super) fn warning(ui: &mut egui::Ui, ov: &ImportOverlay) -> bool {
    if !ov.extract_frames || ov.rolls != rpe_catalog::RollPolicy::Unpack {
        return true;
    }
    let summary = selected(ui, ov);
    if summary.pending > 0 {
        ui.weak("Checking for RAW bursts…");
        return false;
    }
    if summary.bursts > 0 || summary.missing > 0 {
        if summary.bursts > 0 {
            ui.weak(format!(
                "RAW bursts to unpack into separate DNG files: {}",
                summary.bursts
            ));
        }
        if summary.missing > 0 {
            ui.weak(format!("Couldn’t check {} file(s) for RAW bursts. Any burst frames will be extracted as separate DNG files.", summary.missing));
        }
        if !ov.copy {
            ui.label("After checking the extracted frames, Spiteroom will move the original RAW bursts to the Trash or Recycle Bin. Choose Copy to keep the originals.");
        }
    }
    true
}
