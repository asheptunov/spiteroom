//! Replay one library history entry. A photo changed after the action keeps
//! its newer value and is reported.
use super::*;
use rpe_catalog::{collections as db, DevelopVersionId};

pub(crate) struct Edit {
    pub(crate) asset: AssetId,
    pub(crate) version: DevelopVersionId,
    pub(crate) before: Box<DevelopSettings>,
    pub(crate) after: Box<DevelopSettings>,
}

pub(super) fn cull(app: &mut RpeApp, batch: Culls, undo: bool, kept: &mut Vec<AssetId>) -> Culls {
    let mut applied = Vec::new();
    for (id, old, new) in batch {
        let (from, to) = if undo { (&new, &old) } else { (&old, &new) };
        let Some(a) = app.asset(id) else { continue };
        // Rate reset edits three fields in one step. Don't replay any of
        // the batch on this photo if a later edit changed one of them.
        let changed_since =
            |changed: bool, now_from: bool, now_to: bool| changed && !now_from && !now_to;
        if changed_since(
            from.rating != to.rating,
            a.cull.rating == from.rating,
            a.cull.rating == to.rating,
        ) || changed_since(
            from.flag != to.flag,
            a.cull.flag == from.flag,
            a.cull.flag == to.flag,
        ) || changed_since(
            from.label != to.label,
            a.cull.label == from.label,
            a.cull.label == to.label,
        ) || changed_since(
            from.tags != to.tags,
            a.cull.tags == from.tags,
            a.cull.tags == to.tags,
        ) {
            kept.push(id);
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
            kept.push(id);
        }
    }
    applied
}

pub(super) fn collection(
    app: &mut RpeApp,
    id: i64,
    added: &[AssetId],
    undo: bool,
    kept: &mut Vec<AssetId>,
) -> bool {
    let result = if undo {
        db::remove(&app.session.catalog, id, added)
    } else {
        db::add(&app.session.catalog, id, added)
    };
    if result.is_err() {
        kept.extend_from_slice(added);
        return false;
    }
    albums::refresh(app);
    true
}

pub(super) fn edits(
    app: &mut RpeApp,
    edits: EditBatch,
    undo: bool,
    kept: &mut Vec<AssetId>,
) -> (EditBatch, EditBatch, Option<String>) {
    let mut applied = Vec::new();
    let mut retry = Vec::new();
    let mut reason = None;
    for item in edits {
        match restore(app, &item.1, undo) {
            Restored::Applied => applied.push(item),
            Restored::Conflict => kept.push(item.1.asset),
            Restored::Retry(error) => {
                reason.get_or_insert(error);
                retry.push(item);
            }
        }
    }
    (applied, retry, reason)
}

enum Restored {
    Applied,
    Conflict,
    Retry(String),
}

fn catalog_failure(error: rpe_catalog::CatalogError) -> Restored {
    match error {
        rpe_catalog::CatalogError::AssetNotFound(_)
        | rpe_catalog::CatalogError::DevelopVersionNotFound(_)
        | rpe_catalog::CatalogError::DevelopVersionAssetMismatch { .. } => Restored::Conflict,
        other => Restored::Retry(other.to_string()),
    }
}

fn restore(app: &mut RpeApp, edit: &Edit, undo: bool) -> Restored {
    let (from, to) = if undo {
        (&edit.after, &edit.before)
    } else {
        (&edit.before, &edit.after)
    };
    let catalog = &app.session.catalog;
    let current = match catalog.active_develop_version(edit.asset) {
        Ok(current) => current,
        Err(error) => return catalog_failure(error),
    };
    if current.id != edit.version {
        return Restored::Conflict;
    }
    if current.develop == **to {
        return Restored::Applied;
    }
    if current.develop != **from {
        return Restored::Conflict;
    }
    if current.develop.profile != to.profile {
        if let Err(error) = crate::ui_dcp::check(app, edit.asset, to) {
            return Restored::Retry(error);
        }
    }
    let action = if undo {
        DevelopAction::Undo
    } else {
        DevelopAction::Redo
    };
    let entry = match app.session.catalog.commit_develop(edit.version, to, action) {
        Ok(entry) => entry,
        Err(error) => return catalog_failure(error),
    };
    if let Some(asset) = app.asset_mut(edit.asset) {
        asset.develop = (**to).clone();
    }
    if app.develop.working_id == Some(edit.asset)
        && app.develop.working_version == Some(edit.version)
    {
        app.develop.replace_working((**to).clone(), &mut app.canvas);
        app.develop.history.settled = (**to).clone();
        if let Some(entry) = entry {
            app.develop.develop_history.insert(0, entry.into());
        }
    }
    Restored::Applied
}

/// What an undo or redo from the editor changed: the photo may not be the one
/// on screen.
pub(super) fn summary(app: &RpeApp, step: &Step, undo: bool) -> Option<String> {
    let verb = if undo { "Undid" } else { "Redid" };
    let batch = match step {
        Step::Edits { edits, .. } => {
            let count = edits.len();
            let photos = if count == 1 { "photo" } else { "photos" };
            return Some(format!("{verb} paste edits on {count} {photos}."));
        }
        Step::Cull(batch) => batch,
        _ => return None,
    };
    let kinds = [
        ("rating", batch.iter().any(|(_, a, b)| a.rating != b.rating)),
        ("flag", batch.iter().any(|(_, a, b)| a.flag != b.flag)),
        (
            "color label",
            batch.iter().any(|(_, a, b)| a.label != b.label),
        ),
        ("tag", batch.iter().any(|(_, a, b)| a.tags != b.tags)),
    ];
    let mut changed = kinds.iter().filter(|(_, c)| *c).map(|(name, _)| *name);
    let what = match (changed.next(), changed.next()) {
        (Some(only), None) => format!("the {only} change"),
        _ => "the changes".into(),
    };
    let photos = match batch.as_slice() {
        [(id, ..)] => app.asset(*id)?.display_name(),
        _ => format!("{} photos", batch.len()),
    };
    Some(format!("{verb} {what} to {photos}."))
}

pub(super) fn report(app: &RpeApp, kept: &[AssetId], undo: bool) -> String {
    let verb = if undo { "undo" } else { "redo" };
    let mut names: Vec<String> = kept
        .iter()
        .take(3)
        .filter_map(|&id| Some(app.asset(id)?.display_name()))
        .collect();
    if kept.len() > 3 {
        names.push(format!("{} more", kept.len() - 3));
    }
    let photos = if kept.len() == 1 { "photo" } else { "photos" };
    format!(
        "Could not {verb} {} {photos} changed since: {}.",
        kept.len(),
        names.join(", ")
    )
}

pub(super) fn add_traveled_step(stack: &mut Vec<(u64, Step)>, seq: u64, step: Step) {
    let (edits, from_develop) = match step {
        Step::Edits {
            edits,
            from_develop,
        } => (edits, from_develop),
        other => {
            stack.push((seq, other));
            return;
        }
    };
    if let Some((_, Step::Edits { edits: prior, .. })) =
        stack.iter_mut().find(|(stamp, _)| *stamp == seq)
    {
        prior.extend(edits);
        prior.sort_by_key(|(order, _)| *order);
    } else {
        stack.push((
            seq,
            Step::Edits {
                edits,
                from_develop,
            },
        ));
    }
}

#[test]
fn completed_retry_rejoins_the_original_step_in_photo_order() {
    let step = |order: &[usize]| Step::Edits {
        edits: order
            .iter()
            .map(|&position| {
                (
                    position,
                    Edit {
                        asset: position as AssetId,
                        version: 1,
                        before: Box::default(),
                        after: Box::default(),
                    },
                )
            })
            .collect(),
        from_develop: true,
    };
    let mut stack = vec![(9, step(&[0, 2])), (3, Step::Cull(Vec::new()))];
    add_traveled_step(&mut stack, 9, step(&[1, 3]));
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].0, 9);
    assert_eq!(stack[1].0, 3);
    let Step::Edits {
        edits,
        from_develop,
    } = &stack[0].1
    else {
        panic!("expected the grouped paste");
    };
    assert!(*from_develop);
    assert_eq!(
        edits.iter().map(|item| item.0).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
}
