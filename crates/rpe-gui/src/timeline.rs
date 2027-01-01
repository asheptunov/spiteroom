//! Undo and Redo in the editor (#600). The open photo's edits and the library's
//! cull marks and grouped pastes keep separate histories, but each change
//! takes its place in one order of time. Undo acts on the latest of the two, and Redo
//! on the one that was undone last.

use super::*;

/// Save `previous` as the state one Develop edit ago.
pub(crate) fn push_edit(app: &mut RpeApp, previous: DevelopSettings) {
    let seq = v2_library::stamp_edit(app);
    app.develop.history.undo.push((seq, previous));
    app.develop.history.redo.clear();
}

/// Whether the history belongs to the photo and version on screen. Only then
/// may Undo change develop settings.
fn shown(app: &RpeApp) -> bool {
    let develop = &app.develop;
    develop.working_id.is_some()
        && develop.working_id == app.session.active_id()
        && develop.history.asset == develop.working_id
        && develop.history.version == develop.working_version
}

fn unsaved(app: &RpeApp) -> bool {
    shown(app) && app.develop.working() != &app.develop.history.settled
}

/// A slider value still pending at the end of a keyboard run.
fn pending(app: &RpeApp) -> bool {
    app.develop.history.run.is_some() && unsaved(app)
}

/// The time of the edit that Undo or Redo would act on. A step that would
/// leave the photo as it is (a library undo already restored it) is skipped.
fn next_edit(app: &RpeApp, undo: bool) -> Option<u64> {
    let history = &app.develop.history;
    let stack = if undo { &history.undo } else { &history.redo };
    let current = app.develop.working();
    shown(app)
        .then(|| stack.iter().rev().find(|(_, s)| s != current))
        .flatten()
        .map(|(seq, _)| *seq)
}

/// Whether Undo and Redo would do anything in the editor.
pub(crate) fn available(app: &RpeApp) -> [bool; 2] {
    let pending = pending(app);
    [true, false].map(|undo| {
        let any =
            next_edit(app, undo).is_some() || v2_library::newest_editor_action(app, undo).is_some();
        // A pending value can be undone, and saving it ends Redo.
        if undo {
            any || pending
        } else {
            any && !pending
        }
    })
}

pub(crate) fn travel(app: &mut RpeApp, undo: bool) {
    if pending(app) {
        app.commit_edit();
        // It could not be saved. Leave it and both histories alone.
        if unsaved(app) {
            return;
        }
    }
    let edit = next_edit(app, undo);
    let shared = v2_library::newest_editor_action(app, undo);
    let edit_first = match (edit, shared) {
        (Some(edit), Some((_, shared))) => (edit > shared) == undo,
        (edit, _) => edit.is_some(),
    };
    if edit_first {
        travel_edit(app, undo);
    } else if let Some((at, _)) = shared {
        v2_library::travel_editor_action(app, undo, at);
    }
}

fn travel_edit(app: &mut RpeApp, undo: bool) {
    let current = app.develop.working().clone();
    let history = &mut app.develop.history;
    let stack = if undo {
        &mut history.undo
    } else {
        &mut history.redo
    };
    while stack.last().is_some_and(|(_, s)| *s == current) {
        stack.pop();
    }
    let Some((seq, next)) = stack.last().cloned() else {
        return;
    };
    if let Some(error) = app_history::profile_error(app, &next) {
        app.status = error;
        return;
    }
    let action = if undo {
        DevelopAction::Undo
    } else {
        DevelopAction::Redo
    };
    app.develop.replace_working(next.clone(), &mut app.canvas);
    if app.persist_working(action) {
        let history = &mut app.develop.history;
        let (from, to) = if undo {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        from.pop();
        to.push((seq, current));
        history.settled = next;
        history.pending_action = DevelopAction::Auto;
    } else {
        // Nothing half-changed: show what is saved.
        app.develop
            .replace_working(current.clone(), &mut app.canvas);
        if let Some(asset) = app.develop.working_id.and_then(|id| app.asset_mut(id)) {
            asset.develop = current;
        }
        let verb = if undo { "undo" } else { "redo" };
        app.status = format!("Couldn\u{2019}t save the {verb}. Try again.");
    }
}
