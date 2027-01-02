use super::*;

/// Primary deletion requires an explicit surviving replacement.
#[test]
fn delete_version_rejects_primary_without_an_explicit_replacement() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.delete_version(primary_id);

    assert_eq!(
        app.develop.develop_versions.len(),
        1,
        "Primary is still present"
    );
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "the active version is unchanged"
    );
    assert!(app.status.contains("Choose a surviving version"));
}

#[test]
fn deleting_primary_promotes_the_explicit_survivor_in_develop() {
    let (mut app, asset_id) = app_in_develop();
    let source_path = app.asset(asset_id).unwrap().path.clone();
    let primary_id = app.develop.working_version.unwrap();
    app.create_version();
    let replacement_id = app.develop.working_version.unwrap();
    let replacement_ordinal = app
        .develop
        .develop_versions
        .iter()
        .find(|version| version.id == replacement_id)
        .unwrap()
        .ordinal;
    app.develop.working_mut().exposure = 0.75;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    app.select_version(primary_id);

    let primary_ordinal = app
        .develop
        .develop_versions
        .iter()
        .find(|version| version.id == primary_id)
        .unwrap()
        .ordinal;
    app.delete_version_with_primary(
        primary_id,
        Some(primary_ordinal),
        Some((replacement_id, replacement_ordinal)),
    );

    assert_eq!(app.develop.working_version, Some(replacement_id));
    assert_eq!(app.develop.working().exposure, 0.75);
    assert_eq!(app.develop.develop_versions.len(), 1);
    assert!(app.develop.develop_versions[0].is_primary);
    assert_eq!(app.develop.develop_versions[0].id, replacement_id);
    assert_eq!(app.asset(asset_id).unwrap().path, source_path);
}

#[test]
fn primary_delete_opens_a_replacement_choice_before_mutating() {
    use egui_kittest::{kittest::Queryable, Harness};
    let (mut app, _) = app_in_develop();
    app.create_version();
    let primary_name = app
        .develop
        .develop_versions
        .iter()
        .find(|version| version.is_primary)
        .unwrap()
        .name
        .clone();
    let mut harness = Harness::new_ui_state(|ui, app: &mut RpeApp| app.versions_controls(ui), app);
    let delete_primary = format!("Delete  ({primary_name})");
    harness.get_by_label(&delete_primary).click();
    harness.run();
    assert!(harness.state().overlays.settings.is_none());
    assert_eq!(harness.state().develop.develop_versions.len(), 2);
    harness.get_by_label("Choose replacement Primary");
    harness.get_by_label(
        "Deleting Primary permanently removes its edits, History, and Snapshots. The photo and surviving versions are kept.",
    );
    harness.get_by_label("Delete Primary").click();
    harness.run();
    assert_eq!(harness.state().develop.develop_versions.len(), 2);
}
