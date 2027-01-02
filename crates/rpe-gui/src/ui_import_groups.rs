//! Import layout uses source indices throughout. Sorting and collapsing never
//! reorder the scan or change the checkboxes the importer reads.
use super::{gallery::plan, ImportOverlay};
use crate::v2;
use egui::Ui;
use rpe_catalog::{AssetId, Catalog};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};
#[path = "ui_import_timeline.rs"]
mod timeline;
pub(super) use timeline::header;
#[path = "ui_import_manual.rs"]
mod manual;
pub(super) use manual::confirm;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    None,
    Shoots,
    Folders,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Shoots => "Shoots",
            Self::Folders => "Source folder",
        }
    }
}

#[derive(Default)]
pub(crate) struct View {
    pub mode: Option<Mode>,
    pub(super) edits: manual::Edits,
    pub(crate) prefs: super::organization::Prefs,
    closed: HashSet<egui::Id>,
    visible: Vec<egui::Id>,
    names: HashMap<Vec<usize>, (String, Option<String>)>,
    editing: Option<(egui::Id, String)>,
    focus: bool,
    pub(super) hovered: Option<usize>,
    pub(super) jump: Option<usize>,
    pub notice: Option<String>,
}
impl View {
    pub fn reset_source(&mut self) {
        *self = Self {
            mode: self.mode,
            prefs: std::mem::take(&mut self.prefs),
            ..Default::default()
        };
    }
    fn current(&self, ov: &ImportOverlay) -> Mode {
        if self.mode == Some(Mode::Shoots) && !ov.organization.group {
            return Mode::None;
        }
        self.mode.unwrap_or(if ov.organization.group {
            Mode::Shoots
        } else {
            Mode::None
        })
    }
    pub fn by_shoot(&self, ov: &ImportOverlay) -> bool {
        self.current(ov) == Mode::Shoots
    }
    pub fn cancel_edit(&mut self) -> bool {
        self.editing.take().is_some() || self.edits.split.take().is_some()
    }
    pub fn editing(&self) -> bool {
        self.editing.is_some() || self.edits.busy()
    }
    pub fn titles(&self, ov: &ImportOverlay) -> Titles {
        let mut out = Titles::default();
        if ov.organization.group {
            for (members, (title, existing)) in &self.names {
                if self.edits.groups.contains_key(&members[0]) {
                    continue;
                }
                let n = out.requests.len();
                for &i in members {
                    out.by_path.insert(ov.rows[i].0.path.clone(), n);
                }
                out.requests
                    .push((title.clone(), existing.clone(), Vec::new()));
            }
        }
        out
    }
}
#[derive(Default)]
pub(crate) struct Titles {
    by_path: HashMap<PathBuf, usize>,
    requests: Vec<(String, Option<String>, Vec<AssetId>)>,
}
impl Titles {
    pub fn track(&mut self, sources: Vec<(PathBuf, Vec<AssetId>)>) {
        for (path, ids) in sources {
            if let Some(&n) = self.by_path.get(&path) {
                self.requests[n].2.extend(ids);
            }
        }
    }
    pub fn apply(self, c: &Catalog) -> rpe_catalog::Result<()> {
        rpe_catalog::shoots::name_imported(c, &self.requests)
    }
}
pub(super) fn controls(ui: &mut Ui, ov: &mut ImportOverlay, organization_available: bool) {
    let mut mode = ov.gallery.current(ov);
    ui.horizontal_wrapped(|ui| {
        ui.label("Group by");
        v2::dropdown("import groups")
            .selected_text(mode.label())
            .show_ui(ui, |ui| {
                for choice in [Mode::None, Mode::Shoots, Mode::Folders] {
                    if choice == Mode::Shoots && !organization_available {
                        continue;
                    }
                    if choice == Mode::Shoots && !ov.organization.group {
                        ui.add_enabled(false, egui::Button::selectable(false, choice.label()))
                            .on_disabled_hover_text(
                                "Open Folders and turn on Group into shoots under Destination.",
                            );
                        continue;
                    }
                    if ui
                        .selectable_value(&mut mode, choice, choice.label())
                        .changed()
                    {
                        ov.gallery.mode = Some(choice);
                        ov.gallery.cancel_edit();
                    }
                }
            });
        let view = &mut ov.gallery;
        if mode == Mode::Shoots
            && !view.edits.groups.is_empty()
            && ui
                .button("Reset grouping")
                .on_hover_text(
                    "Remove manual splits and merges and regroup by the selected interval.",
                )
                .clicked()
        {
            view.reset_groups();
        }
        if mode != Mode::None && !view.visible.is_empty() {
            let all = view.visible.iter().all(|id| view.closed.contains(id));
            if ui
                .button(if all { "Expand all" } else { "Collapse all" })
                .clicked()
            {
                if all {
                    view.closed.clear()
                } else {
                    view.closed.extend(&view.visible)
                }
            }
        }
    });
}

#[path = "ui_import_dates.rs"]
mod dates;
pub(crate) struct Section {
    pub ids: Vec<usize>,
    key: egui::Id,
    collapse_key: egui::Id,
    title: String,
    existing: Option<String>,
    detail: String,
    relative: String,
    ticks: Vec<f32>,
    times: Vec<Option<[u8; 8]>>,
    editable: bool,
}
impl Section {
    fn plain(title: String, ids: Vec<usize>) -> Self {
        let key = egui::Id::new((&title, ids.first()));
        Self {
            key,
            collapse_key: key,
            ids,
            title,
            existing: None,
            detail: String::new(),
            relative: String::new(),
            times: vec![],
            ticks: vec![],
            editable: false,
        }
    }
    fn shot(s: plan::Shoot, editable: bool, shared: bool, today: chrono::NaiveDate) -> Self {
        let ids: Vec<_> = s.members.iter().map(|&(i, _)| i).collect();
        let title = s
            .existing
            .clone()
            .unwrap_or_else(|| rpe_catalog::shoots::suggested(&s.date, &s.start, shared));
        let end = if s.start != s.end {
            format!("–{}", dates::clock(&s.end))
        } else {
            String::new()
        };
        let prefix = if s.existing.is_some() {
            "Existing shoot · "
        } else {
            ""
        };
        Self {
            key: egui::Id::new(("shoot", &ids)),
            // Probes arrive in source order. Anchor collapse to the first
            // probed member, even when an earlier capture arrives later.
            collapse_key: egui::Id::new(("shoot collapse", ids.iter().min())),
            ids,
            title,
            existing: s.existing,
            relative: dates::relative(&s.date, today),
            detail: format!("{prefix}{}  {}{end}", s.date, dates::clock(&s.start)),
            times: s.times,
            ticks: vec![],
            editable,
        }
    }
}
fn shots(ov: &mut ImportOverlay, summary: plan::Summary) -> Vec<Section> {
    let mut used = vec![false; ov.rows.len()];
    let mut sections = vec![];
    let mut clock = vec![];
    let mut counts = HashMap::new();
    for s in &summary.shoots {
        *counts.entry(s.date.clone()).or_insert(0) += 1;
    }
    let today = chrono::Local::now().date_naive();
    for shoot in summary.shoots {
        let shared = counts[&shoot.date] > 1;
        for &(i, time) in &shoot.members {
            used[i] = true;
            clock.push(time);
        }
        sections.push(Section::shot(
            shoot,
            ov.organization.group && summary.pending == 0,
            shared,
            today,
        ));
    }
    if summary.pending == 0 && ov.organization.group {
        ov.gallery.capture(&sections, &clock);
    }
    let axis = timeline::axis(&clock);
    let mut from = 0;
    for section in &mut sections {
        let end = from + section.ids.len();
        section.ticks = axis[from..end].to_vec();
        from = end;
    }
    let mut rest = BTreeMap::new();
    for (i, (c, on)) in ov.rows.iter().enumerate() {
        if !used[i] {
            let label = if c.already_imported {
                "Already in catalog"
            } else if !on {
                "Unchecked"
            } else if summary.pending > 0 {
                "Reading capture times…"
            } else {
                "Ungrouped or skipped"
            };
            rest.entry(label).or_insert_with(Vec::new).push(i);
        }
    }
    sections.extend(
        rest.into_iter()
            .map(|(title, ids)| Section::plain(title.into(), ids)),
    );
    if ov.organization.group && summary.pending == 0 && !ov.gallery.names.is_empty() {
        let n = ov.gallery.names.len();
        let valid: HashSet<_> = sections
            .iter()
            .filter(|s| !s.ticks.is_empty())
            .map(|s| s.ids.as_slice())
            .collect();
        ov.gallery.names.retain(|k, _| valid.contains(k.as_slice()));
        if n != ov.gallery.names.len() {
            ov.gallery.notice = Some("Grouping changed. Rename the affected shoots again.".into());
        }
    }
    sections
}
pub(super) enum Row {
    Header(usize),
    Photos(Vec<usize>),
}
pub(super) struct Layout {
    pub rows: Vec<Row>,
    pub offsets: Vec<f32>,
    pub height: f32,
    pub sections: Vec<Section>,
    pub order: Vec<usize>,
}
impl Layout {
    pub fn row_of(&self, photo: usize) -> Option<usize> {
        let holds = |r: &Row| matches!(r, Row::Photos(ids) if ids.contains(&photo));
        self.rows.iter().position(holds)
    }
    /// The first photo in a row that starts at `y` or below, and where it is.
    pub fn first_from(&self, y: f32) -> Option<(usize, f32)> {
        let at = self.offsets.partition_point(|&o| o < y);
        self.rows
            .iter()
            .zip(&self.offsets)
            .skip(at)
            .find_map(|(row, &y)| match row {
                Row::Photos(ids) => Some((*ids.first()?, y)),
                Row::Header(_) => None,
            })
    }
    /// Lift the previous heading away as the next reaches the top margin.
    pub fn pinned(&self, scroll: f32) -> Option<(usize, f32)> {
        let end = self
            .offsets
            .partition_point(|&at| at <= scroll)
            .min(self.rows.len());
        let header = |r: &Row| matches!(r, Row::Header(_));
        let row = self.rows[..end].iter().rposition(header)?;
        let next = self.rows[end..]
            .iter()
            .position(header)
            .map_or(self.height, |d| self.offsets[end + d]);
        let height = self.offsets[row + 1] - self.offsets[row];
        Some((row, scroll.min(next - height)))
    }
}
pub(super) fn layout(ui: &Ui, ov: &mut ImportOverlay, cols: usize, stride: f32) -> Layout {
    let mode = ov.gallery.current(ov);
    let shots_needed =
        mode == Mode::Shoots || !ov.gallery.names.is_empty() || !ov.gallery.edits.groups.is_empty();
    let planned = if shots_needed {
        let summary = plan::selected(ui, ov);
        shots(ov, summary)
    } else {
        vec![]
    };
    let sections = match mode {
        Mode::None => vec![Section::plain(String::new(), (0..ov.rows.len()).collect())],
        Mode::Shoots => planned,
        Mode::Folders => {
            let mut folders = BTreeMap::new();
            for (i, (c, _)) in ov.rows.iter().enumerate() {
                folders
                    .entry(c.path.parent().unwrap_or(std::path::Path::new("")))
                    .or_insert_with(Vec::new)
                    .push(i);
            }
            folders
                .into_iter()
                .map(|(p, ids)| Section::plain(p.display().to_string(), ids))
                .collect()
        }
    };
    let view = &mut ov.gallery;
    view.visible.clear();
    let mut offsets = vec![];
    let mut rows = vec![];
    let mut order = vec![];
    let mut y = 0.;
    for (n, section) in sections.iter().enumerate() {
        if mode != Mode::None {
            view.visible.push(section.collapse_key);
            offsets.push(y);
            rows.push(Row::Header(n));
            y += 50.;
            if view.closed.contains(&section.collapse_key) {
                continue;
            }
        }
        for chunk in section.ids.chunks(cols) {
            offsets.push(y);
            rows.push(Row::Photos(chunk.to_vec()));
            order.extend_from_slice(chunk);
            y += stride;
        }
    }
    if view
        .editing
        .as_ref()
        .is_some_and(|(key, _)| mode == Mode::None || !sections.iter().any(|s| s.key == *key))
    {
        view.cancel_edit();
    }
    offsets.push(y);
    Layout {
        rows,
        offsets,
        height: y,
        sections,
        order,
    }
}
#[cfg(test)]
#[path = "ui_import_group_tests.rs"]
mod tests;
