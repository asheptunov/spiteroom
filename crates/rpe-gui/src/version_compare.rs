//! Compare a saved version against the current working buffer. Keep identities
//! here, never copies of either recipe: edits and renames must show immediately.
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Pair {
    photo: AssetId,
    edited: DevelopVersionId,
    other: DevelopVersionId,
    previous: BeforeAfter,
}

fn row(app: &RpeApp, id: DevelopVersionId) -> Option<&DevelopVersion> {
    app.develop
        .develop_versions
        .iter()
        .find(|v| v.id == id && Some(v.asset_id) == app.develop.working_id)
}

pub(crate) fn active(app: &RpeApp) -> Option<DevelopVersionId> {
    let pair = app.preview_state.versions?;
    (app.session.module() == Module::Develop
        && app.session.active_id() == Some(pair.photo)
        && app.develop.working_id == Some(pair.photo)
        && app.develop.working_version == Some(pair.edited)
        && row(app, pair.edited).is_some()
        && row(app, pair.other).is_some())
    .then_some(pair.other)
}

pub(crate) fn open(app: &mut RpeApp, other: DevelopVersionId) -> bool {
    let (Some(photo), Some(edited)) = (app.develop.working_id, app.develop.working_version) else {
        return false;
    };
    if app.session.module() != Module::Develop
        || app.session.active_id() != Some(photo)
        || other == edited
        || row(app, other).is_none()
        || row(app, edited).is_none()
        || app.mask_edit().is_some()
        || app.crop_edit().is_some()
    {
        return false;
    }
    let previous = app
        .preview_state
        .versions
        .map_or_else(|| app.preview_state.before_after(), |p| p.previous);
    if app.preview_state.versions.is_none() {
        app.set_comparison_shell(ComparisonShell::Split);
    }
    app.preview_state.versions = Some(Pair {
        photo,
        edited,
        other,
        previous,
    });
    true
}

pub(crate) fn close(app: &mut RpeApp) -> bool {
    let Some(pair) = app.preview_state.versions.take() else {
        return false;
    };
    *app.preview_state.before_after_mut() = BeforeAfter {
        holding_before: false,
        ..pair.previous
    };
    true
}

pub(crate) fn reconcile(app: &mut RpeApp) {
    if app.preview_state.versions.is_some() && active(app).is_none() {
        close(app);
    }
}

pub(crate) fn rows(app: &RpeApp) -> Option<[&DevelopVersion; 2]> {
    Some([
        row(app, active(app)?)?,
        row(app, app.develop.working_version?)?,
    ])
}

pub(crate) fn reference(app: &RpeApp) -> Option<crate::ui_preview::comparison::Reference> {
    let [a, b] = rows(app)?;
    Some(crate::ui_preview::comparison::Reference::version(
        a.id,
        a.develop.clone(),
        [a.name.clone(), b.name.clone()],
        app.develop.working(),
        app.comparison().shell,
    ))
}

#[cfg(test)]
#[path = "version_compare_tests.rs"]
mod tests;
