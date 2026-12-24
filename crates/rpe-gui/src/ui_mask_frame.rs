//! AI masks that were selected on another frame of a burst (#561). Up to 0.5.0
//! a later frame got the first frame's selection, and saved masks keep it.
use super::*;
use rpe_core::RasterSource;
use subject_select::{AiTarget, SubjectTarget, SubjectTargetKind};

/// What to select again, if this component does not come from `frame`. The
/// first frame was always right.
fn outdated(component: &MaskComponent, frame: u32) -> Option<AiTarget> {
    let MaskGeometry::Raster {
        source,
        frame: made_from,
        ..
    } = &component.geometry
    else {
        return None;
    };
    // Before targets were recorded there was only Select Subject.
    let source = source.unwrap_or(RasterSource::Subject);
    let ai = AiTarget::ALL
        .into_iter()
        .find(|ai| ai.raster_source() == source)?;
    (frame > 0 && *made_from != Some(frame)).then_some(ai)
}

/// Offer to redo a selection that may show the wrong frame.
pub(super) fn notice(app: &mut RpeApp, ui: &mut egui::Ui, (mask, component): (usize, usize)) {
    let Some(asset) = app.session.active_id().and_then(|id| app.asset(id)) else {
        return;
    };
    let photo = (asset.id, asset.path.clone());
    let found = &app.develop.working().masks[mask].components[component];
    let Some(ai) = outdated(found, asset.frame_index) else {
        return;
    };
    let op = found.op;
    ui.label("This AI mask may be from another frame of the burst.");
    let update = ui
        .add_enabled(!app.subject.is_busy(), egui::Button::new("Update mask"))
        .on_hover_text(format!(
            "Select {} again from this frame",
            ai.label().to_lowercase()
        ));
    if update.clicked() {
        let kind = SubjectTargetKind::Replace { mask, component };
        app.start_subject(ui.ctx(), photo, kind, op, ai);
    }
}

/// The edit an AI selection looks at. A mask that is being updated is left out,
/// because its adjustments still sit on the wrong part of the photo.
pub(crate) fn seen(edit: &DevelopSettings, kind: SubjectTargetKind) -> DevelopSettings {
    let mut edit = edit.clone();
    if let SubjectTargetKind::Replace { mask, .. } = kind {
        if mask < edit.masks.len() {
            edit.masks.remove(mask);
        }
    }
    edit
}

/// Put a finished selection in place of the old one. How the component
/// combines, its range and the mask's adjustments are left as they are.
pub(crate) fn replace(
    app: &mut RpeApp,
    geometry: MaskGeometry,
    target: &SubjectTarget,
    (mask, component): (usize, usize),
) {
    let frame = app.asset(target.asset).map_or(0, |a| a.frame_index);
    let masks = &mut app.develop.working_mut().masks;
    let found = masks
        .get_mut(mask)
        .and_then(|m| m.components.get_mut(component))
        .filter(|c| outdated(c, frame) == Some(target.ai));
    let Some(found) = found else {
        app.status = "The mask changed before its update finished. Nothing was updated.".into();
        return;
    };
    found.geometry = geometry;
    found.anchor = Some(target.anchor);
    if let Some(edit) = app.mask_edit_mut() {
        edit.overlay = None;
    }
    app.stage_working(DevelopAction::Mask);
}

#[cfg(test)]
#[path = "ui_mask_frame_tests.rs"]
mod tests;
