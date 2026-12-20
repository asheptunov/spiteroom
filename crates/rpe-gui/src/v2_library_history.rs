//! One library history entry per selection edit. Photo development and the
//! frozen review queue keep their own undo semantics.
use super::*;
use rpe_catalog::CullState;

type Batch = Vec<(AssetId, CullState, CullState)>;

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Batch>,
    redo: Vec<Batch>,
}

impl History {
    pub(super) fn prune(&mut self, assets: &crate::snapshot::AssetSnapshot) {
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain_mut(|batch| {
                batch.retain(|(id, _, _)| assets.get(*id).is_some());
                !batch.is_empty()
            });
        }
    }
    pub(super) fn remove_tags(&mut self) {
        for stack in [&mut self.undo, &mut self.redo] {
            stack.retain(|batch| batch.iter().all(|(_, a, b)| a.tags == b.tags));
        }
    }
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
    if app.session.module() != Module::Library {
        return Vec::new();
    }
    app.cull_targets()
        .into_iter()
        .filter_map(|id| Some((id, app.asset(id)?.cull.clone())))
        .collect()
}

pub(crate) fn record(app: &mut RpeApp, before: Vec<(AssetId, CullState)>) {
    let changes: Batch = before
        .into_iter()
        .filter_map(|(id, old)| {
            let new = &app.asset(id)?.cull;
            (*new != old).then(|| (id, old, new.clone()))
        })
        .collect();
    if changes.is_empty() {
        return;
    }
    let h = &mut app.review.changes;
    h.redo.clear();
    if h.undo.len() >= 64 {
        h.undo.remove(0);
    }
    h.undo.push(changes);
}

fn travel(app: &mut RpeApp, undo: bool) {
    let history = &mut app.review.changes;
    let Some(batch) = (if undo {
        history.undo.pop()
    } else {
        history.redo.pop()
    }) else {
        return;
    };
    let mut applied = Vec::new();
    for (id, old, new) in batch {
        let (from, to) = if undo { (&new, &old) } else { (&old, &new) };
        let Some(a) = app.asset(id) else { continue };
        // Rate reset edits three fields in one step. Don't replay any of
        // the batch on this photo if a later edit changed one of them.
        if (from.rating != to.rating && a.cull.rating != from.rating)
            || (from.flag != to.flag && a.cull.flag != from.flag)
            || (from.label != to.label && a.cull.label != from.label)
            || (from.tags != to.tags && a.cull.tags != from.tags)
        {
            continue;
        }
        if from.rating != to.rating {
            app.set_rating(id, to.rating);
        }
        if from.flag != to.flag {
            app.set_flag(id, to.flag);
        }
        if from.label != to.label {
            app.set_label(id, to.label);
        }
        if from.tags != to.tags {
            for tag in from.tags.iter().filter(|t| !to.tags.contains(t)) {
                let _ = app.session.catalog.remove_tag(id, tag);
            }
            for tag in to.tags.iter().filter(|t| !from.tags.contains(t)) {
                let _ = app.session.catalog.add_tag(id, tag);
            }
            app.resync_tags(id);
        }
        if app.asset(id).is_some_and(|a| {
            (from.rating == to.rating || a.cull.rating == to.rating)
                && (from.flag == to.flag || a.cull.flag == to.flag)
                && (from.label == to.label || a.cull.label == to.label)
                && (from.tags == to.tags || a.cull.tags == to.tags)
        }) {
            applied.push((id, old, new));
        } else {
            app.status = "Could not update photo metadata.".into();
        }
    }
    if !applied.is_empty() {
        let h = &mut app.review.changes;
        if undo {
            h.redo.push(applied)
        } else {
            h.undo.push(applied)
        }
        keep_visible(app);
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
