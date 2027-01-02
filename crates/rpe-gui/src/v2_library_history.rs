//! One library history entry per action: culling and tags on any number of
//! photos, collection membership, pasted edits and renames. Every entry carries
//! its place in time so the editor can order it against its own edits.
use super::*;
use rpe_catalog::{rename::Renamed, CullState};

#[path = "v2_library_history_apply.rs"]
mod apply;
pub(crate) use apply::Edit;

type Culls = Vec<(AssetId, CullState, CullState)>;
// The position travels with the edit when a retry splits a step in two.
type EditBatch = Vec<(usize, Edit)>;

enum Step {
    Cull(Culls),
    Collection {
        id: i64,
        added: Vec<AssetId>,
    },
    Edits {
        edits: EditBatch,
        from_develop: bool,
    },
    Rename(Vec<Renamed>),
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<(u64, Step)>,
    redo: Vec<(u64, Step)>,
    /// Counts changes of either kind, library and Develop.
    clock: u64,
}

impl History {
    pub(super) fn prune(&mut self, assets: &crate::snapshot::AssetSnapshot) {
        let present = |id: AssetId| assets.get(id).is_some();
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain_mut(|(_, step)| match step {
                Step::Cull(batch) => {
                    batch.retain(|(id, _, _)| present(*id));
                    !batch.is_empty()
                }
                Step::Collection { added, .. } => {
                    added.retain(|&id| present(id));
                    !added.is_empty()
                }
                Step::Edits { edits, .. } => {
                    edits.retain(|(_, edit)| present(edit.asset));
                    !edits.is_empty()
                }
                Step::Rename(_) => true,
            });
        }
    }
    pub(super) fn remove_tags(&mut self) {
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain(|(_, step)| match step {
                Step::Cull(batch) => batch.iter().all(|(_, a, b)| a.tags == b.tags),
                _ => true,
            });
        }
    }
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }
}

fn add(stack: &mut Vec<(u64, Step)>, seq: u64, step: Step) {
    if stack.len() >= 64 {
        stack.remove(0);
    }
    stack.push((seq, step));
}

/// A new library change: nothing undone before it can be redone over it.
fn push(app: &mut RpeApp, step: Step) {
    app.develop.history.redo.clear();
    let history = &mut app.review.changes;
    history.redo.clear();
    let seq = history.tick();
    add(&mut history.undo, seq, step);
}

/// A new Develop edit takes the next place in time and drops library redo.
pub(crate) fn stamp_edit(app: &mut RpeApp) -> u64 {
    app.review.changes.redo.clear();
    app.review.changes.tick()
}

/// The latest cull mark or grouped Develop paste on this side of the history.
/// Other Library entries do not participate in the editor's timeline.
pub(crate) fn newest_editor_action(app: &RpeApp, undo: bool) -> Option<(usize, u64)> {
    let history = &app.review.changes;
    let stack = if undo { &history.undo } else { &history.redo };
    let at = stack.iter().rposition(|(_, step)| {
        matches!(
            step,
            Step::Cull(_)
                | Step::Edits {
                    from_develop: true,
                    ..
                }
        )
    })?;
    Some((at, stack[at].0))
}

/// Undo or redo the history entry selected by the editor's timeline.
pub(crate) fn travel_editor_action(app: &mut RpeApp, undo: bool, at: usize) {
    travel_at(app, undo, at);
}

/// Rate, flag or color label `ids` (`Action::Rate`, `Flag` or `Label`, set
/// exactly, never toggled), saved together as one undo step. `false` when
/// nothing could be saved.
pub(crate) fn mark_photos(app: &mut RpeApp, ids: &[AssetId], mark: Action) -> bool {
    let follow = filtered_develop_neighbor(app, ids, mark);
    let saved = change_photos(app, ids, |app| {
        for &id in ids {
            match mark {
                Action::Rate(n) => app.set_rating(id, n),
                Action::Flag(f) => app.set_flag(id, f),
                Action::Label(l) => app.set_label(id, l),
                _ => {}
            }
        }
    });
    let excluded = |&(active, _): &(AssetId, AssetId)| {
        saved
            && app
                .asset(active)
                .is_some_and(|asset| !app.browse.cull_filter().matches(asset))
    };
    if let Some((_, next)) = follow.filter(excluded) {
        cursor::switch(app, next);
    }
    saved
}

/// If the open photo is the lone target, remember where to go in the current
/// filmstrip order before the mark can remove it from that order.
fn filtered_develop_neighbor(
    app: &RpeApp,
    ids: &[AssetId],
    mark: Action,
) -> Option<(AssetId, AssetId)> {
    let active = app.session.active_id()?;
    let filter = app.browse.cull_filter();
    let filtered_mark = match mark {
        Action::Rate(_) => filter.rating.is_some(),
        Action::Label(_) => filter.label.is_some(),
        _ => false,
    };
    if app.session.module() != Module::Develop
        || app.review.reviewing()
        || app.session.selection() != [active]
        || ids != [active]
        || !filtered_mark
    {
        return None;
    }
    let visible = app.visible_asset_ids();
    let index = visible.iter().position(|&id| id == active)?;
    let next = visible
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| visible.get(i)))?;
    Some((active, *next))
}

/// Save `change` to the ratings, flags, labels or tags of `ids` as one step.
pub(crate) fn change_photos(
    app: &mut RpeApp,
    ids: &[AssetId],
    change: impl FnOnce(&mut RpeApp),
) -> bool {
    let before = ids
        .iter()
        .filter_map(|&id| Some((id, app.asset(id)?.cull.clone())))
        .collect();
    let saved = crate::bulk::save(app, change);
    if saved {
        record(app, before);
    }
    saved
}

/// "Undo decision" in a review: if that decision is still the latest library
/// change, undo it, so that Undo afterwards goes on to the one before it.
pub(super) fn take_back(app: &mut RpeApp, id: AssetId, previous: Action) -> bool {
    let history = &app.review.changes;
    let Some((_, Step::Cull(batch))) = history.undo.last() else {
        return false;
    };
    let matches = matches!(batch.as_slice(), [(asset, old, _)] if *asset == id
    && match previous {
        Action::Rate(n) => old.rating == n,
        Action::Flag(f) => old.flag == f,
        Action::Label(l) => old.label == l,
        _ => false,
    });
    if matches {
        let at = history.undo.len() - 1;
        travel_at(app, true, at);
    }
    matches
}

pub(crate) fn gallery_actions(app: &RpeApp) -> [bool; 4] {
    let h = &app.review.changes;
    [
        !h.undo.is_empty(),
        !h.redo.is_empty(),
        true,
        !app.cull_targets().is_empty(),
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

fn record(app: &mut RpeApp, before: Vec<(AssetId, CullState)>) {
    let changes: Culls = before
        .into_iter()
        .filter_map(|(id, old)| {
            let new = &app.asset(id)?.cull;
            (*new != old).then(|| (id, old, new.clone()))
        })
        .collect();
    if !changes.is_empty() {
        push(app, Step::Cull(changes));
    }
}
/// `added` holds only the photos that were not members already.
pub(super) fn record_collection(app: &mut RpeApp, id: i64, added: Vec<AssetId>) {
    if !added.is_empty() {
        push(app, Step::Collection { id, added });
    }
}

/// A paste in the editor onto one photo belongs to that photo's own undo.
pub(crate) fn record_edits(app: &mut RpeApp, edits: Vec<Edit>) {
    let from_develop = app.session.module() == Module::Develop;
    let local_single = matches!(edits.as_slice(), [edit]
        if app.develop.working_id == Some(edit.asset)
            && app.develop.working_version == Some(edit.version));
    if edits.is_empty() || (from_develop && local_single) {
        return;
    }
    if from_develop {
        // The active destination commits through normal per-photo history.
        // Promote precisely that newest entry to the grouped paste, so its
        // local snapshot cannot appear as a second Undo or Redo.
        if let Some(edit) = edits.iter().find(|edit| {
            Some(edit.asset) == app.develop.working_id
                && Some(edit.version) == app.develop.working_version
                && *edit.after == *app.develop.working()
        }) {
            let undo = &mut app.develop.history.undo;
            if undo.last().is_some_and(|(seq, before)| {
                *seq == app.review.changes.clock && before == edit.before.as_ref()
            }) {
                undo.pop();
            }
        }
    }
    push(
        app,
        Step::Edits {
            edits: edits.into_iter().enumerate().collect(),
            from_develop,
        },
    );
}

pub(crate) fn clear_redo(app: &mut RpeApp) {
    app.develop.history.redo.clear();
    app.review.changes.redo.clear();
}

/// Add a finished rename to one side of the history.
pub(crate) fn record_rename(app: &mut RpeApp, renamed: Vec<Renamed>, undo: bool) {
    let history = &mut app.review.changes;
    let seq = history.tick();
    let stack = if undo {
        &mut history.undo
    } else {
        &mut history.redo
    };
    if !renamed.is_empty() {
        add(stack, seq, Step::Rename(renamed));
    }
}

fn travel(app: &mut RpeApp, undo: bool) {
    let history = &app.review.changes;
    let len = if undo { &history.undo } else { &history.redo }.len();
    if let Some(at) = len.checked_sub(1) {
        travel_at(app, undo, at);
    }
}

fn travel_at(app: &mut RpeApp, undo: bool, at: usize) {
    let history = &app.review.changes;
    let next = if undo { &history.undo } else { &history.redo }
        .get(at)
        .map(|(_, step)| step);
    // A running rename may still add to the history.
    if app.overlays.rename.is_busy() || matches!(next, Some(Step::Rename(_))) {
        if let Some(reason) = crate::rename_flow::blocked(app) {
            app.status = reason;
            return;
        }
    }
    let history = &mut app.review.changes;
    let stack = if undo {
        &mut history.undo
    } else {
        &mut history.redo
    };
    if at >= stack.len() {
        return;
    }
    let (seq, step) = stack.remove(at);
    let editing = app.session.module() == Module::Develop;
    let mut kept = Vec::new();
    let mut retry_status = None;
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
                stack.insert(at, (seq, Step::Cull(again)));
                return;
            }
            Some(applied).filter(|b| !b.is_empty()).map(Step::Cull)
        }
        Step::Collection { id, added } => apply::collection(app, id, &added, undo, &mut kept)
            .then_some(Step::Collection { id, added }),
        Step::Edits {
            edits,
            from_develop,
        } => {
            let (applied, retry, reason) = apply::edits(app, edits, undo, &mut kept);
            if let Some(reason) = reason {
                let count = retry.len();
                let verb = if undo { "undo" } else { "redo" };
                let photos = if count == 1 { "photo" } else { "photos" };
                retry_status = Some(format!(
                    "Could not {verb} edits for {count} {photos}. Try again. {reason}"
                ));
                let h = &mut app.review.changes;
                let stack = if undo { &mut h.undo } else { &mut h.redo };
                stack.insert(
                    at,
                    (
                        seq,
                        Step::Edits {
                            edits: retry,
                            from_develop,
                        },
                    ),
                );
            }
            (!applied.is_empty()).then_some(Step::Edits {
                edits: applied,
                from_develop,
            })
        }
        // Finishes in the background and records itself.
        Step::Rename(renamed) => {
            if let Err(problem) = crate::rename_flow::travel(app, renamed, undo) {
                app.status = problem.to_string();
            }
            return;
        }
    };
    let mut done = None;
    if let Some(step) = applied {
        if editing || matches!(&step, Step::Edits { .. }) {
            done = apply::summary(app, &step, undo);
        }
        let h = &mut app.review.changes;
        let stack = if undo { &mut h.redo } else { &mut h.undo };
        apply::add_traveled_step(stack, seq, step);
        // In the editor the open photo must stay open.
        if !editing {
            keep_visible(app);
        }
    }
    if !kept.is_empty() {
        let report = apply::report(app, &kept, undo);
        app.status = match retry_status {
            Some(retry) => format!("{retry} {report}"),
            None => report,
        };
    } else if let Some(status) = retry_status.or(done) {
        app.status = status;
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
