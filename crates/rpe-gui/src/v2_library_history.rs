//! One library history entry per action on several photos: culling, tags,
//! collection membership, pasted edits and renames. Photo development and the frozen
//! review queue keep their own undo semantics.
use super::*;
use rpe_catalog::{rename::Renamed, CullState};

#[path = "v2_library_history_apply.rs"]
mod apply;
pub(crate) use apply::Edit;

type Culls = Vec<(AssetId, CullState, CullState)>;

enum Step {
    Cull(Culls),
    Collection { id: i64, added: Vec<AssetId> },
    Edits(Vec<Edit>),
    Rename(Vec<Renamed>),
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl History {
    pub(super) fn prune(&mut self, assets: &crate::snapshot::AssetSnapshot) {
        let present = |id: AssetId| assets.get(id).is_some();
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain_mut(|step| match step {
                Step::Cull(batch) => {
                    batch.retain(|(id, _, _)| present(*id));
                    !batch.is_empty()
                }
                Step::Collection { added, .. } => {
                    added.retain(|&id| present(id));
                    !added.is_empty()
                }
                Step::Edits(edits) => {
                    edits.retain(|edit| present(edit.asset));
                    !edits.is_empty()
                }
                Step::Rename(_) => true,
            });
        }
    }
    pub(super) fn remove_tags(&mut self) {
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain(|step| match step {
                Step::Cull(batch) => batch.iter().all(|(_, a, b)| a.tags == b.tags),
                _ => true,
            });
        }
    }
    fn push(&mut self, step: Step) {
        self.redo.clear();
        add(&mut self.undo, step);
    }
}

fn add(stack: &mut Vec<Step>, step: Step) {
    if stack.len() >= 64 {
        stack.remove(0);
    }
    stack.push(step);
}

pub(crate) fn gallery_actions(app: &RpeApp) -> [bool; 4] {
    let h = &app.review.changes;
    [
        !h.undo.is_empty(),
        !h.redo.is_empty(),
        true,
        app.session.active_id().is_some() || app.session.selection_len() > 0,
    ]
}

pub(crate) fn gallery_action(app: &mut RpeApp, side: Side) {
    if app.session.module() != Module::Library {
        return;
    }
    match side {
        Side::Next if gallery_actions(app)[3] => app.open_delete_prompt(),
        Side::Undo | Side::Redo => travel(app, side == Side::Undo),
        _ => {}
    }
}

pub(crate) fn capture(app: &RpeApp) -> Vec<(AssetId, CullState)> {
    let targets = app.cull_targets();
    // A batch set in the editor is undone from the Library. One photo there has
    // nothing batched to restore.
    if app.session.module() != Module::Library && targets.len() < 2 {
        return Vec::new();
    }
    targets
        .into_iter()
        .filter_map(|id| Some((id, app.asset(id)?.cull.clone())))
        .collect()
}

pub(crate) fn record(app: &mut RpeApp, before: Vec<(AssetId, CullState)>) {
    let changes: Culls = before
        .into_iter()
        .filter_map(|(id, old)| {
            let new = &app.asset(id)?.cull;
            (*new != old).then(|| (id, old, new.clone()))
        })
        .collect();
    if !changes.is_empty() {
        app.review.changes.push(Step::Cull(changes));
    }
}

/// `added` holds only the photos that were not members already.
pub(super) fn record_collection(app: &mut RpeApp, id: i64, added: Vec<AssetId>) {
    if !added.is_empty() {
        app.review.changes.push(Step::Collection { id, added });
    }
}

/// A paste in the editor onto one photo belongs to that photo's own undo.
pub(crate) fn record_edits(app: &mut RpeApp, edits: Vec<Edit>) {
    if edits.len() > 1 || (app.session.module() == Module::Library && !edits.is_empty()) {
        app.review.changes.push(Step::Edits(edits));
    }
}

pub(crate) fn clear_redo(app: &mut RpeApp) {
    app.review.changes.redo.clear();
}

/// Add a finished rename to one side of the history.
pub(crate) fn record_rename(app: &mut RpeApp, renamed: Vec<Renamed>, undo: bool) {
    let history = &mut app.review.changes;
    let stack = if undo {
        &mut history.undo
    } else {
        &mut history.redo
    };
    if !renamed.is_empty() {
        add(stack, Step::Rename(renamed));
    }
}

fn travel(app: &mut RpeApp, undo: bool) {
    let history = &app.review.changes;
    let next = if undo { &history.undo } else { &history.redo }.last();
    // A running rename may still add to the history.
    if app.overlays.rename.is_busy() || matches!(next, Some(Step::Rename(_))) {
        if let Some(reason) = crate::rename_flow::blocked(app) {
            app.status = reason;
            return;
        }
    }
    let history = &mut app.review.changes;
    let Some(step) = (if undo {
        history.undo.pop()
    } else {
        history.redo.pop()
    }) else {
        return;
    };
    let mut kept = Vec::new();
    let applied = match step {
        Step::Cull(batch) => {
            let again = batch.clone();
            let mut applied = Vec::new();
            if !crate::bulk::save(app, |app| {
                applied = apply::cull(app, batch, undo, &mut kept);
            }) {
                // Nothing changed, so the same step can be tried again.
                let h = &mut app.review.changes;
                let stack = if undo { &mut h.undo } else { &mut h.redo };
                stack.push(Step::Cull(again));
                return;
            }
            Some(applied).filter(|b| !b.is_empty()).map(Step::Cull)
        }
        Step::Collection { id, added } => apply::collection(app, id, &added, undo, &mut kept)
            .then_some(Step::Collection { id, added }),
        Step::Edits(edits) => Some(apply::edits(app, edits, undo, &mut kept))
            .filter(|e| !e.is_empty())
            .map(Step::Edits),
        // Finishes in the background and records itself.
        Step::Rename(renamed) => {
            if let Err(problem) = crate::rename_flow::travel(app, renamed, undo) {
                app.status = problem.to_string();
            }
            return;
        }
    };
    if let Some(step) = applied {
        let h = &mut app.review.changes;
        if undo {
            h.redo.push(step)
        } else {
            h.undo.push(step)
        }
        keep_visible(app);
    }
    if !kept.is_empty() {
        app.status = apply::report(app, &kept, undo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_metadata_history_persists_mixed_values_and_branches() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
        app.session.enter_module(Module::Library);
        app.session.select(ids.clone());
        app.set_rating(ids[0], 1);
        app.rate_selection(4);
        gallery_action(&mut app, Side::Undo);
        assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 1);
        assert_eq!(app.asset(ids[1]).unwrap().cull.rating, 0);
        gallery_action(&mut app, Side::Redo);
        assert_eq!(
            app.session
                .catalog
                .get(ids[0])
                .unwrap()
                .unwrap()
                .cull
                .rating,
            4
        );
        app.add_tag_to_targets("sky");
        gallery_action(&mut app, Side::Undo);
        assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
        app.flag_selection(Flag::Pick);
        assert!(!gallery_actions(&app)[1]);
        gallery_action(&mut app, Side::Undo);
        assert_eq!(app.asset(ids[1]).unwrap().cull.flag, Flag::Unflagged);
    }
}

#[cfg(test)]
#[path = "v2_library_history_tests.rs"]
mod batch_tests;
