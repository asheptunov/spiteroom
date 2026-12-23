use super::smoke_helpers::*;
use super::*;

/// Painting saves the whole mask at every stroke, so a photo opens with only the
/// names of its steps (#529). Restoring one must still bring back its contents.
#[test]
fn a_much_painted_photo_reopens_and_restores_an_early_stroke() {
    let (mut app, id) = app_in_develop();
    let mut early = None;
    for stroke in 1..=40 {
        let mut mask = Mask::from_geometry(default_radial_geometry());
        mask.adjustments.exposure = stroke as f32 / 40.0;
        app.develop.working_mut().masks = vec![mask];
        app.stage_working(DevelopAction::Mask);
        app.commit_edit();
        if stroke == 3 {
            early = Some((
                app.develop.develop_history[0].id,
                app.develop.working().clone(),
            ));
        }
    }
    let shown = app.develop.develop_history.clone();
    app.develop.working_id = None;
    app.sync_working();
    assert_eq!(app.develop.working_id, Some(id));
    assert_eq!(app.develop.develop_history, shown);

    let (step, expected) = early.unwrap();
    app.restore_history_entry(step);
    assert_eq!(app.develop.working().masks.len(), 1);
    assert_eq!(
        app.develop.working().masks[0].adjustments,
        expected.masks[0].adjustments
    );
    assert_eq!(app.develop.develop_history.len(), shown.len() + 1);
}
