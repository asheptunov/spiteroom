//! Background probe for the import plan, independent of thumbnail decoding.
use super::*;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};
type Capture = (i64, String);
type Probe = (PathBuf, Option<(PathBuf, usize, Option<Capture>)>);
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
pub(crate) struct Shoot {
    pub members: Vec<(usize, i64)>,
    pub hovered_time: Option<String>,
    pub date: String,
    pub existing: Option<String>,
    pub start: String,
    pub end: String,
    pub count: usize,
}
#[derive(Default)]
pub(crate) struct Summary {
    pub dates: BTreeSet<PathBuf>,
    pub shoots: Vec<Shoot>,
    pub undated: usize,
    pub bursts: usize,
    pub missing: usize,
    pub pending: usize,
}
pub(crate) fn selected(ui: &egui::Ui, ov: &ImportOverlay) -> Summary {
    if ov.scanning() {
        return Summary {
            pending: ov.rows.len(),
            ..Default::default()
        };
    }
    let dates = ov.gallery.by_shoot(ov)
        || ov.organization.group
        || ov.organization.managed
        || (ov.copy && ov.dated);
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
                            return Some((PathBuf::new(), n, None));
                        }
                        let meta = rpe_core::probe_frame(&path, 0).ok()?;
                        Some((
                            rpe_catalog::import::dated_subdir(meta.captured_at.as_deref(), &path),
                            n,
                            meta.captured_at.as_deref().and_then(|s| {
                                rpe_catalog::shoots::instant(s).map(|t| (t, s.to_owned()))
                            }),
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
    let mut times = Vec::new();
    for (i, (c, checked)) in ov.rows.iter().enumerate() {
        if !checked {
            continue;
        }
        match rows.get(i) {
            Some((path, Some((dir, n, day)))) if path == &c.path => {
                if *n > 1 {
                    summary.bursts += 1;
                    if ov.rolls == rpe_catalog::RollPolicy::Skip {
                        continue;
                    }
                }
                if ov.organization.group || ov.gallery.by_shoot(ov) {
                    if let Some((t, ts)) = day {
                        times.push((*t, ts.as_str(), i));
                    } else {
                        summary.undated += 1;
                    }
                }
                if !summary.dates.contains(dir) {
                    summary.dates.insert(dir.clone());
                }
            }
            Some(_) => summary.missing += 1,
            None => summary.pending += 1,
        }
    }
    cluster(&mut summary, times, ov);
    summary
}
pub(in crate::ui_import_overlay) fn cluster(
    summary: &mut Summary,
    mut times: Vec<(i64, &str, usize)>,
    ov: &ImportOverlay,
) {
    times.sort_unstable();
    let mut last = None;
    let mut previous = None;
    for (t, ts, i) in times {
        let hovered_time = (ov.gallery.hovered == Some(i)).then(|| ts[11..19].to_owned());
        let block = ov.gallery.edits.groups.get(&i);
        let existing = if block.is_none() {
            ov.shoots.at(t, ov.gap)
        } else {
            None
        };
        if let Some(prev) = summary.shoots.last_mut().filter(|s| {
            if block.is_some() || previous.is_some() {
                return block == previous;
            }
            last.is_some_and(|a| !rpe_catalog::shoots::separated(a, t, ov.gap))
                && (existing.is_none() || s.existing.is_none() || s.existing.as_deref() == existing)
        }) {
            if hovered_time.is_some() {
                prev.hovered_time = hovered_time;
            }
            prev.members.push((i, t));
            prev.count += 1;
            if prev.existing.is_none() {
                prev.existing = existing.map(str::to_owned);
            }
            prev.end = if ts[..10] == prev.date {
                ts[11..16].to_owned()
            } else {
                ts[..16].replace('T', " ")
            };
        } else {
            summary.shoots.push(Shoot {
                hovered_time,
                members: vec![(i, t)],
                date: ts[..10].to_owned(),
                existing: existing.map(str::to_owned),
                start: ts[11..16].into(),
                end: ts[11..16].into(),
                count: 1,
            });
        }
        previous = block;
        last = Some(t);
    }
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
        crate::v2::note(ui, format!("Reading dates for {} photos…", summary.pending));
    }
    if summary.missing > 0 {
        crate::v2::note(
            ui,
            format!("Dates unavailable for {} files", summary.missing),
        );
    }
}
pub(super) fn warning(ui: &mut egui::Ui, ov: &ImportOverlay) -> bool {
    if !ov.extract_frames || ov.rolls != rpe_catalog::RollPolicy::Unpack {
        return true;
    }
    let summary = selected(ui, ov);
    if summary.pending > 0 {
        crate::v2::note(ui, "Checking for RAW bursts…");
        return false;
    }
    if summary.bursts > 0 || summary.missing > 0 {
        if summary.bursts > 0 {
            crate::v2::note(
                ui,
                format!(
                    "RAW bursts to unpack into separate DNG files: {}",
                    summary.bursts
                ),
            );
        }
        if summary.missing > 0 {
            crate::v2::note(ui, format!("Couldn’t check {} file(s) for RAW bursts. Any burst frames will be extracted as separate DNG files.", summary.missing));
        }
        if !ov.copy && !ov.organization.managed {
            ui.label("Separate DNGs need extra space. After the import, you can choose whether to delete the original bursts.");
        }
    }
    true
}
