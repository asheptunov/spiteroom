//! Build previews only from scanned photos. No second filesystem walk, link
//! following, metadata reads or recursive calls on the UI thread.
use super::*;
use rpe_catalog::ScanCandidate;
use std::{collections::BTreeMap, path::Path};

pub(super) fn path_row(ui: &mut Ui, path: &mut String, hint: &str) -> (bool, egui::Response) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let pick = ui.button("Browse…").on_hover_text(hint).clicked();
            // TextEdit includes its own horizontal margins in desired_width.
            let width = ui.available_width().max(30.);
            let response = ui.add(v2::field(path).hint_text(hint).desired_width(width));
            (pick, response)
        })
        .inner
    })
    .inner
}

#[derive(Default, Clone, Copy)]
struct Count {
    available: usize,
    selected: usize,
}
type Row = (ScanCandidate, bool);

fn hierarchy<'a>(root: &'a Path, rows: &'a [Row]) -> BTreeMap<&'a Path, Count> {
    let mut direct = BTreeMap::<&Path, Count>::new();
    // The scan is sorted. Aggregate runs before looking up folder paths.
    for run in rows.chunk_by(|a, b| a.0.path.parent() == b.0.path.parent()) {
        let Some(folder) = run[0].0.path.parent() else {
            continue;
        };
        let count = direct.entry(folder).or_default();
        for (photo, checked) in run {
            if !photo.already_imported {
                count.available += 1;
                count.selected += usize::from(*checked);
            }
        }
    }
    let mut tree = BTreeMap::<&Path, Count>::new();
    if !root.as_os_str().is_empty() {
        tree.entry(root).or_default();
    }
    // Multi-file drops need not share a root. Group by containing folder
    // without offering another drive's unrelated ancestors for selection.
    for (&folder, count) in &direct {
        let branch = if root.as_os_str().is_empty() {
            folder
                .ancestors()
                .filter(|p| direct.contains_key(p))
                .last()
                .unwrap_or(folder)
        } else {
            root
        };
        for path in folder.ancestors() {
            let total = tree.entry(path).or_default();
            total.available += count.available;
            total.selected += count.selected;
            if path == branch || !path.starts_with(branch) {
                break;
            }
        }
    }
    tree
}
fn set_branch(rows: &mut [Row], folder: &Path, value: bool) {
    for (photo, checked) in rows {
        if photo.path.starts_with(folder) {
            *checked = value && !photo.already_imported;
        }
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn source(ui: &mut Ui, ov: &mut ImportOverlay, mirror: bool) {
    if !ov.scanned || ov.error.is_some() {
        return;
    }
    let root = Path::new(ov.dir.trim());
    let tree = hierarchy(root, &ov.rows);
    let mut change = None;
    let mut stack: Vec<&Path> = Vec::new();
    let folders: Vec<_> = tree
        .into_iter()
        .map(|(folder, count)| {
            while stack.last().is_some_and(|p| !folder.starts_with(*p)) {
                stack.pop();
            }
            let depth = stack.len();
            stack.push(folder);
            (folder, count, depth)
        })
        .collect();
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt(("folder preview", mirror))
        .max_height(4. * (height + ui.spacing().item_spacing.y))
        .auto_shrink([false, true])
        .show_rows(ui, height, folders.len(), |ui, visible| {
            for &(folder, count, depth) in &folders[visible] {
                let mut checked = count.available > 0 && count.selected == count.available;
                let name = if depth == 0 && root.as_os_str().is_empty() {
                    folder.display().to_string()
                } else {
                    folder_name(folder)
                };
                ui.horizontal(|ui| {
                    ui.add_space(depth.min(7) as f32 * 12.);
                    ui.add_enabled_ui(!mirror && count.available > 0, |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        let label = format!("{name} ({}/{})", count.selected, count.available);
                        if v2::import_branch(
                            ui,
                            &mut checked,
                            label,
                            count.selected > 0 && count.selected < count.available,
                        )
                        .on_hover_text(folder.display().to_string())
                        .changed()
                        {
                            change = Some((folder.to_owned(), checked));
                        }
                    });
                });
            }
        });
    if let Some((folder, value)) = change {
        set_branch(&mut ov.rows, &folder, value);
    }
}

pub(super) fn destination(ui: &mut Ui, ov: &ImportOverlay) {
    let dest = Path::new(ov.copy_dest.trim());
    if dest.as_os_str().is_empty() {
        ui.weak("Choose a folder for the copies.");
        return;
    }
    ui.add(egui::Label::new(folder_name(dest)).truncate())
        .on_hover_text(dest.display().to_string());
    if ov.dated {
        // Capture dates are available only after probing, during import.
        for (indent, label) in [(14., "YYYY"), (28., "YYYY-MM-DD")] {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.label(label);
            });
        }
        ui.weak("Spiteroom uses the capture date, then the file date. Photos without a date go in “undated”.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branch_checks_cover_descendants_only_and_skip_duplicates() {
        let root = Path::new("source");
        let mut rows = ["one/a.raw", "one/two/b.raw", "one/two/c.raw", "ones/d.raw"].map(|p| {
            (
                ScanCandidate {
                    path: root.join(p),
                    file_size: 1,
                    already_imported: p.ends_with("c.raw"),
                },
                false,
            )
        });
        let folder = root.join("one");
        set_branch(&mut rows, &folder, true);
        assert!(rows[0].1 && rows[1].1 && !rows[2].1 && !rows[3].1);
        let tree = hierarchy(root, &rows);
        assert_eq!(tree[root].available, 3);
        assert_eq!(tree[root].selected, 2);
        assert_eq!(tree[folder.as_path()].available, 2);
        let dropped = hierarchy(Path::new(""), &rows);
        assert_eq!(dropped[folder.as_path()].selected, 2);
        set_branch(&mut rows, &folder.join("two"), false);
        assert!(rows[0].1 && !rows[1].1);
    }
}

#[test]
fn folder_field_uses_the_full_row() {
    egui_kittest::Harness::new_ui(|ui| {
        let mut path = String::new();
        ui.set_width(330.);
        let left = ui.next_widget_position().x;
        let (_, field) = path_row(ui, &mut path, "Folder");
        assert!(
            (field.rect.left() - left).abs() < 2.,
            "{:?} vs {left}",
            field.rect
        );
    });
}
