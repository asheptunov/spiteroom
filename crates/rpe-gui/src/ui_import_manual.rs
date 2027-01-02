use super::*;
use egui::Id;

#[derive(Default)]
pub(in crate::ui_import_overlay) struct Edits {
    pub(in crate::ui_import_overlay) groups: HashMap<usize, usize>,
    proposals: Vec<Block>,
    pub(super) split: Option<Id>,
    pub(super) merge: Option<(Id, Id, String)>,
}
struct Block {
    key: Id,
    ids: Vec<usize>,
    times: Vec<i64>,
    title: String,
    existing: Option<String>,
}
impl Block {
    fn joins(&self, b: &Self) -> bool {
        self.existing.is_none()
            && b.existing.is_none()
            && self.times[0].abs_diff(b.times[0]) < 500_000_000_000
    }
}
impl Edits {
    pub(super) fn busy(&self) -> bool {
        self.split.is_some() || self.merge.is_some()
    }
    fn pair(&self, a: Id, b: Id) -> Option<(&Block, &Block)> {
        self.proposals
            .windows(2)
            .find(|w| w[0].key == a && w[1].key == b && w[0].joins(&w[1]))
            .map(|w| (&w[0], &w[1]))
    }
}
impl View {
    pub(super) fn capture(&mut self, sections: &[Section], clock: &[i64]) {
        let mut from = 0;
        self.edits.proposals = sections
            .iter()
            .map(|s| {
                let times = clock[from..from + s.ids.len()].to_vec();
                from += s.ids.len();
                Block {
                    key: s.key,
                    ids: s.ids.clone(),
                    times,
                    title: self
                        .names
                        .get(&s.ids)
                        .map_or_else(|| s.title.clone(), |x| x.0.clone()),
                    existing: s.existing.clone(),
                }
            })
            .collect();
        if self
            .edits
            .split
            .is_some_and(|id| !self.edits.proposals.iter().any(|b| b.key == id))
        {
            self.edits.split = None;
        }
    }
    pub(crate) fn arrange(&self, ov: &ImportOverlay, plan: &mut rpe_catalog::ProbePlan) {
        if !ov.organization.group || self.edits.groups.is_empty() {
            return;
        }
        // Match the complete preview in this run. Otherwise an automatic
        // neighbor could absorb a manual block when the interval increases.
        for b in &self.edits.proposals {
            let edited = self.edits.groups.contains_key(&b.ids[0]);
            for &i in &b.ids {
                plan.set_manual_shoot(
                    ov.rows[i].0.path.clone(),
                    rpe_catalog::shoots::Manual {
                        first: b.ids[0],
                        cut: edited.then_some(b.times[0]),
                        existing: b.existing.clone(),
                        title: self
                            .names
                            .get(&b.ids)
                            .map_or_else(|| b.title.clone(), |x| x.0.clone()),
                    },
                );
            }
        }
    }
    pub(in crate::ui_import_overlay) fn instruction(&self) -> Option<&str> {
        if self.edits.split.is_some() {
            Some("Select the first photo of the new shoot. Press Escape to cancel.")
        } else {
            self.notice.as_deref()
        }
    }
    pub(super) fn reset_groups(&mut self) {
        self.names
            .retain(|ids, _| !self.edits.groups.contains_key(&ids[0]));
        self.edits = Edits::default();
        self.cancel_edit();
        self.notice = None;
    }
    pub(super) fn rename(&mut self, s: &Section, name: String) {
        if let Some(other) = self
            .edits
            .proposals
            .iter()
            .find(|b| b.key != s.key && b.title.eq_ignore_ascii_case(&name))
        {
            for (a, b) in [(other.key, s.key), (s.key, other.key)] {
                if self.edits.pair(a, b).is_some() {
                    self.edits.merge = Some((a, b, name));
                    return;
                }
            }
            self.notice =
                Some("That name is in use. Only adjacent new shoots can merge here.".into());
            return;
        }
        if name == s.title {
            self.names.remove(&s.ids);
        } else {
            self.names.insert(s.ids.clone(), (name, s.existing.clone()));
        }
        self.editing = None;
        self.notice = None;
    }
    pub(super) fn join(&mut self, a: Id, b: Id, name: String) {
        let Some((left, right)) = self.edits.pair(a, b) else {
            return;
        };
        let ids = [left.ids.as_slice(), right.ids.as_slice()].concat();
        self.names.remove(&left.ids);
        self.names.remove(&right.ids);
        self.edits.groups.extend(ids.iter().map(|&i| (i, ids[0])));
        self.names.insert(ids, (name, None));
        self.editing = None;
        self.notice = None;
    }
    pub(super) fn split_at(&mut self, key: Id, n: usize) {
        let Some(b) = self.edits.proposals.iter().find(|b| b.key == key) else {
            return;
        };
        if b.existing.is_some() || n == 0 || n >= b.ids.len() || b.times[n] == b.times[n - 1] {
            return;
        }
        let (left, right) = b.ids.split_at(n);
        if let Some(name) = self.names.remove(&b.ids) {
            self.names.insert(left.to_vec(), name);
        }
        for part in [left, right] {
            self.edits.groups.extend(part.iter().map(|&i| (i, part[0])));
        }
        self.edits.split = None;
        self.notice = None;
    }
    pub(in crate::ui_import_overlay) fn split_tile(
        &mut self,
        ui: &Ui,
        i: usize,
        tile: &egui::Response,
    ) -> bool {
        let Some(key) = self.edits.split else {
            return false;
        };
        let Some(b) = self.edits.proposals.iter().find(|b| b.key == key) else {
            return false;
        };
        let Some(n) = b.ids.iter().position(|&v| v == i) else {
            return false;
        };
        if n == 0 || b.times[n] == b.times[n - 1] {
            tile.clone().on_hover_text("Choose a later capture time.");
            return true;
        }
        let r = tile.rect;
        let lit = ui.ctx().animate_bool_with_time(
            tile.id.with("cut"),
            tile.hovered() || tile.has_focus(),
            if v2::motion(ui.ctx()) { 0.12 } else { 0. },
        );
        let x = r.left() - 4.;
        if lit > 0. {
            ui.painter().vline(
                x,
                r.y_range(),
                (
                    1. + lit * 2.,
                    ui.visuals().hyperlink_color.gamma_multiply(lit),
                ),
            );
        }
        tile.clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Start a new shoot here");
        if tile.clicked() {
            self.split_at(key, n);
            ui.ctx().request_repaint();
        }
        true
    }
}
pub(super) fn menu(ui: &mut Ui, view: &mut View, s: &Section) {
    let Some(n) = view.edits.proposals.iter().position(|b| b.key == s.key) else {
        return;
    };
    let b = &view.edits.proposals[n];
    if view.edits.split == Some(s.key) {
        if v2::icon(ui, "Cancel split", "close")
            .on_hover_text("Cancel split")
            .clicked()
        {
            view.edits.split = None;
        }
        return;
    }
    let more = v2::icon(ui, "Edit grouping", "more").on_hover_text("Merge or split shoots");
    crate::mouse_click::menu(&more).show(|ui| {
        let prev = n
            .checked_sub(1)
            .and_then(|j| view.edits.proposals.get(j))
            .filter(|a| a.joins(b));
        if ui
            .add_enabled(prev.is_some(), egui::Button::new("Merge with previous"))
            .on_disabled_hover_text("Choose adjacent new shoots on the same camera timeline.")
            .clicked()
        {
            if let Some(a) = prev {
                view.edits.merge = Some((a.key, b.key, a.title.clone()));
            }
            ui.close();
        }
        let next = view.edits.proposals.get(n + 1).filter(|a| a.joins(b));
        if ui
            .add_enabled(next.is_some(), egui::Button::new("Merge with next"))
            .on_disabled_hover_text("Choose adjacent new shoots on the same camera timeline.")
            .clicked()
        {
            if let Some(a) = next {
                view.edits.merge = Some((b.key, a.key, b.title.clone()));
            }
            ui.close();
        }
        let can_split = b.existing.is_none() && b.times.first() != b.times.last();
        if ui
            .add_enabled(can_split, egui::Button::new("Split before photo"))
            .on_disabled_hover_text("Choose a new shoot with at least two capture times.")
            .clicked()
        {
            view.edits.split = Some(s.key);
            view.closed.remove(&s.collapse_key);
            ui.close();
        }
    });
}
pub(in crate::ui_import_overlay) fn confirm(ctx: &egui::Context, view: &mut View) -> bool {
    let Some((a, b, name)) = view.edits.merge.clone() else {
        return false;
    };
    let Some((l, r)) = view.edits.pair(a, b) else {
        view.edits.merge = None;
        return true;
    };
    let mut accept = false;
    let mut cancel = false;
    let close = super::super::dialog::choice(ctx, "Merge shoots?", |ui| {
        ui.label(format!(
            "Combine {} and {} into one shoot named “{name}” ({} photos)?",
            l.title,
            r.title,
            l.ids.len() + r.ids.len()
        ));
        ui.horizontal(|ui| {
            cancel = ui.button("Cancel").clicked();
            accept = ui.button("Merge shoots").clicked();
        });
    });
    if accept {
        view.join(a, b, name);
    }
    if accept || cancel || close {
        view.edits.merge = None;
        ctx.request_repaint();
    }
    true
}
