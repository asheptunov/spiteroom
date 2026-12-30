//! A standalone profile and a metadata-only DNG, both built from scratch.
use rpe_catalog::dcp::{ProfileError, ProfileStore};
use rpe_core::{
    dcp::{CameraInput, CameraWhite},
    DecodedRaw, DevelopSettings, Profile,
};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

#[path = "support/dcp_fixture.rs"]
mod synthetic;
use synthetic::fixture;

fn raw() -> DecodedRaw {
    DecodedRaw {
        metadata: serde_json::from_value(serde_json::json!({
            "make":"Test","model":"Camera","orientation":"Normal","width":16,"height":16,
            "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
            "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
        }))
        .unwrap(),
        width: 16,
        height: 16,
        samples: vec![512; 256],
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn input() -> CameraInput {
    CameraInput::new("Test Camera".into(), CameraWhite::Neutral([1.; 3]))
}

#[test]
fn picker_lists_only_usable_registered_profiles_for_the_current_camera() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("profiles");
    let store = ProfileStore::new(&root);
    assert!(store.compatible(&input()).unwrap().is_empty());
    let source = dir.path().join("selected.dcp");
    fs::write(&source, fixture(true, "Test Camera")).unwrap();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let id = store.bind(&mut settings, &input(), &source).unwrap();
    fs::copy(&source, root.join("unregistered.dcp")).unwrap();
    assert_eq!(store.ids().unwrap(), vec![id]);
    assert_eq!(store.name(id).unwrap(), "Test Profile");
    assert_eq!(
        store.compatible(&input()).unwrap(),
        vec![(id, "Test Profile".into())]
    );
    let other = CameraInput::new("Other Camera".into(), CameraWhite::Neutral([1.; 3]));
    assert!(matches!(
        store.validate(id, &other),
        Err(ProfileError::WrongCamera)
    ));
    assert!(store.compatible(&other).unwrap().is_empty());
    fs::write(root.join(format!("{id}.dcp")), b"changed").unwrap();
    // Keep the ID for diagnostics even when the picker must hide it.
    assert_eq!(store.ids().unwrap(), vec![id]);
    assert!(store.compatible(&input()).unwrap().is_empty());
    assert!(matches!(
        store.validate(id, &input()),
        Err(ProfileError::Changed(_))
    ));
}

#[test]
fn registration_distinguishes_repair_from_a_different_profile_with_the_same_name() {
    let dir = tempfile::tempdir().unwrap();
    let selected = dir.path().join("selected.dcp");
    let store = ProfileStore::new(dir.path().join("profiles"));
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    assert!(matches!(
        store.select(&mut settings, &input(), None, Some(true)),
        Err(ProfileError::NoSelection)
    ));
    fs::write(&selected, fixture(true, "Test Camera")).unwrap();
    let original = store.bind(&mut settings, &input(), &selected).unwrap();
    assert!(!store.summary(original).unwrap().has_tone_curve);
    assert!(settings.dcp_highlights && settings.dcp_camera_boundary);
    // Relinking or changing Camera tone on an older selection cannot
    // upgrade the saved profile mapping as a side effect.
    settings.dcp_highlights = false;
    settings.dcp_camera_boundary = false;
    store
        .select(&mut settings, &input(), None, Some(true))
        .unwrap();
    store.bind(&mut settings, &input(), &selected).unwrap();
    assert!(settings.dcp_camera_tone);
    assert!(!settings.dcp_highlights && !settings.dcp_camera_boundary);
    fs::write(&selected, synthetic::with_curve("Test Camera")).unwrap();
    let before = settings.clone();
    assert!(matches!(
        store.select(&mut settings, &input(), Some(&selected), Some(true)),
        Err(ProfileError::EmbeddedTone)
    ));
    assert_eq!(settings, before);
    assert_eq!(store.compatible(&input()).unwrap().len(), 1);
    let other = store.bind(&mut settings, &input(), &selected).unwrap();
    assert_ne!(original, other);
    assert!(settings.dcp_camera_boundary);
    assert!(store.summary(other).unwrap().has_tone_curve);
    assert!(!settings.dcp_camera_tone);
    assert!(matches!(
        store.select(&mut settings, &input(), None, Some(true)),
        Err(ProfileError::EmbeddedTone)
    ));
}

#[test]
fn new_hdr_imports_are_blocked_but_existing_profiles_can_be_replayed_and_repaired() {
    check_import_and_repair(
        &synthetic::build(true, "Test Camera", false, Some(1), None),
        ProfileError::UnsupportedHdr,
    );
}

#[test]
fn spatial_gain_maps_are_blocked_only_for_new_imports() {
    for tag in [52525, 52544] {
        check_import_and_repair(
            &synthetic::build(true, "Test Camera", false, None, Some(tag)),
            ProfileError::UnsupportedGainMap,
        );
    }
}

fn check_import_and_repair(bytes: &[u8], expected: ProfileError) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("profiles");
    let selected = dir.path().join("private.dcp");
    let source = dir.path().join("raw.dng");
    fs::write(&source, fixture(false, "Test Camera")).unwrap();
    let store = ProfileStore::new(&root);
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let fresh = settings.clone();
    let tagged = |range| synthetic::build(true, "Test Camera", false, Some(range), None);
    let id = rpe_core::dcp::ProfileId::from_sha256(Sha256::digest(bytes).into());
    let stored = root.join(format!("{id}.dcp"));
    fs::write(&selected, bytes).unwrap();
    let error = store.bind(&mut settings, &input(), &selected).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
    assert!(!error.to_string().contains("private"));
    assert_eq!(settings, fresh);
    assert!(!root.exists());

    fs::write(&selected, tagged(2)).unwrap();
    assert!(matches!(
        store.bind(&mut settings, &input(), &selected),
        Err(ProfileError::Invalid(_))
    ));
    assert_eq!(settings, fresh);
    assert!(!root.exists());

    // An explicitly marked SDR profile with the same name is supported.
    fs::write(&selected, tagged(0)).unwrap();
    store.bind(&mut settings, &input(), &selected).unwrap();
    fs::write(&selected, bytes).unwrap();
    let error = store.bind(&mut settings, &input(), &selected).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());

    // Simulate a previously registered profile. Both the picker and CLI can
    // use it, and the exact same file can restore a missing active profile.
    fs::write(&stored, bytes).unwrap();
    assert!(store
        .compatible(&input())
        .unwrap()
        .iter()
        .any(|(key, _)| *key == id));
    assert_eq!(store.bind(&mut settings, &input(), &selected).unwrap(), id);
    store
        .select(&mut settings, &input(), None, Some(true))
        .unwrap();
    let saved = settings.clone();
    fs::remove_file(&stored).unwrap();
    assert!(matches!(
        store.resolve(&settings, &raw(), &source),
        Err(ProfileError::Missing(_))
    ));
    assert_eq!(store.bind(&mut settings, &input(), &selected).unwrap(), id);
    assert_eq!(settings, saved);
    assert!(store.resolve(&settings, &raw(), &source).unwrap().is_some());

    fs::write(&stored, b"changed").unwrap();
    assert!(matches!(
        store.resolve(&settings, &raw(), &source),
        Err(ProfileError::Changed(_))
    ));
    for mut edit in [settings, fresh] {
        let before = edit.clone();
        assert!(matches!(
            store.bind(&mut edit, &input(), &selected),
            Err(ProfileError::Changed(_))
        ));
        assert_eq!(edit, before);
    }
    assert_eq!(fs::read(stored).unwrap(), b"changed");
}

#[test]
fn explicit_bind_is_idempotent_and_portable() {
    let dir = tempfile::tempdir().unwrap();
    let selected = dir.path().join("Private source.dcp");
    let raw_file = dir.path().join("input.dng");
    fs::write(&raw_file, fixture(false, "Test Camera")).unwrap();
    let bytes = fixture(true, "Test Camera");
    fs::write(&selected, &bytes).unwrap();
    let store = ProfileStore::for_catalog(&dir.path().join("catalog.sqlite"));
    let mut settings = DevelopSettings::default();
    assert!(store
        .resolve(&settings, &raw(), Path::new("absent"))
        .unwrap()
        .is_none());
    assert!(matches!(
        store.bind(&mut settings, &input(), &selected),
        Err(ProfileError::RequiresV2)
    ));
    assert!(!dir.path().join("dcp-profiles").exists());
    settings.upgrade_process();
    let id = store.bind(&mut settings, &input(), &selected).unwrap();
    assert_eq!(id.to_string(), format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(store.bind(&mut settings, &input(), &selected).unwrap(), id);
    let json = settings.to_json().unwrap();
    assert!(!json.contains("Private"));
    assert!(!json.contains("Test Profile"));
    let settings = DevelopSettings::from_json(&json).unwrap();
    assert_eq!(settings.profile, Profile::Dcp(id));
    fs::remove_file(selected).unwrap();
    let resolved = store
        .resolve(&settings, &raw(), &raw_file)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.name(), "Test Profile");
    fs::write(&raw_file, fixture(false, "Other Camera")).unwrap();
    assert!(matches!(
        store.resolve(&settings, &raw(), &raw_file),
        Err(ProfileError::WrongCamera)
    ));
    let other = ProfileStore::new(dir.path().join("elsewhere"));
    assert!(
        matches!(other.resolve(&settings,&raw(),&raw_file), Err(ProfileError::Missing(i)) if i==id)
    );
}

#[test]
fn reject_bad_bindings_without_altering_edits_or_overwriting_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let store = ProfileStore::new(&root);
    let selected = dir.path().join("selected.dcp");
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let original = settings.clone();
    fs::write(&selected, b"broken").unwrap();
    assert!(matches!(
        store.bind(&mut settings, &input(), &selected),
        Err(ProfileError::Invalid(_))
    ));
    fs::write(&selected, fixture(true, "Other Camera")).unwrap();
    assert!(matches!(
        store.bind(&mut settings, &input(), &selected),
        Err(ProfileError::WrongCamera)
    ));
    fs::write(&selected, fixture(true, "Test Camera")).unwrap();
    let mut bad = input();
    bad.analog_balance[1] = 0.;
    assert!(store.bind(&mut settings, &bad, &selected).is_err());
    assert_eq!(original, settings);
    assert!(!root.exists());
    let id = store.bind(&mut settings, &input(), &selected).unwrap();
    let registered = root.join(format!("{id}.dcp"));
    fs::write(&registered, b"changed").unwrap();
    assert!(
        matches!(store.resolve(&settings,&raw(),&selected),Err(ProfileError::Changed(i)) if i==id)
    );
    settings.reset();
    assert!(matches!(
        store.bind(&mut settings, &input(), &selected),
        Err(ProfileError::Changed(_))
    ));
    assert_eq!(settings, original);
    assert_eq!(fs::read(&registered).unwrap(), b"changed");
    fs::remove_file(&registered).unwrap();
    fs::create_dir(&registered).unwrap();
    settings.profile = Profile::Dcp(id);
    assert!(matches!(
        store.resolve(&settings, &raw(), &selected),
        Err(ProfileError::InvalidStore)
    ));
}

#[test]
fn profile_survives_reopen_on_its_own_version() {
    use rpe_catalog::{Catalog, DevelopAction, NewAsset};
    use rpe_core::{RenderParams, Renderer};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("versions.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let path = dir.path().join("photo.dng");
    let selected = dir.path().join("profile.dcp");
    fs::write(&path, fixture(false, "Test Camera")).unwrap();
    fs::write(&selected, fixture(true, "Test Camera")).unwrap();
    let source = raw();
    let asset = catalog
        .insert_asset(&NewAsset {
            path: path.clone(),
            filename: "photo.dng".into(),
            content_hash: "synthetic".into(),
            file_size: 1000,
            captured_at: None,
            metadata: source.metadata.clone(),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    let primary = catalog.primary_version(asset).unwrap();
    let before = catalog.develop_history(primary.id).unwrap()[0].id;
    let mut edits = primary.develop.clone();
    edits.upgrade_process();
    let store = ProfileStore::for_catalog(&db);
    store.bind(&mut edits, &input(), &selected).unwrap();
    catalog
        .commit_develop(primary.id, &edits, DevelopAction::Auto)
        .unwrap();
    catalog.create_develop_version(asset).unwrap();
    catalog.restore_history(primary.id, before).unwrap();
    drop(catalog);
    fs::remove_file(selected).unwrap();
    let reopened = Catalog::open(&db).unwrap();
    assert_eq!(
        reopened.primary_version(asset).unwrap().develop,
        primary.develop
    );
    let copy = reopened.active_develop_version(asset).unwrap();
    assert_eq!(copy.develop, edits);
    assert!(rpe_catalog::dcp::renderer_for(None, &source, &path, &copy.develop).is_err());
    let renderer =
        rpe_catalog::dcp::renderer_for(reopened.path(), &source, &path, &copy.develop).unwrap();
    let out = renderer
        .render(&source, &copy.develop, &RenderParams::full())
        .unwrap();
    assert!(out.image.rgba[0] > 0);
}

#[test]
fn look_store_binds_verifies_detects_tamper_and_renders_over_dcp() {
    use rpe_catalog::look::{LookError, LookStore};
    const SYNTH_LOOK: &str = concat!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
        r#"<r:Description xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/" r:about="" "#,
        r#"c:PresetType="Look" c:UUID="0123456789abcdef0123456789abcdef" "#,
        r#"c:CameraProfile="Adobe Standard" c:SupportsAmount="False" c:SupportsColor="True" "#,
        r#"c:SupportsMonochrome="False" c:SupportsNormalDynamicRange="True" "#,
        r#"c:SupportsSceneReferred="True" c:SupportsOutputReferred="False" c:HasSettings="True" "#,
        r#"c:LookTable="ACCD0147DEBEDA3BD685F6F8A552ABB8" "#,
        r#"c:Table_ACCD0147DEBEDA3BD685F6F8A552ABB8="z1000KZk$uBRLy1efW)3=X0ezsWAg4hUF71D9e[5P1">"#,
        r#"<c:Name><r:Alt><r:li xml:lang="x-default">Synthetic Look</r:li></r:Alt></c:Name>"#,
        r#"<c:ToneCurvePV2012><r:Seq><r:li>0, 0</r:li><r:li>128, 118</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012>"#,
        r#"</r:Description></r:RDF></x:xmpmeta>"#,
    );

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let look_src = dir.path().join("look.xmp");
    fs::write(&look_src, SYNTH_LOOK).unwrap();
    let dcp_src = dir.path().join("base.dcp");
    fs::write(&dcp_src, fixture(true, "Test Camera")).unwrap();

    let look_store = LookStore::for_catalog(&db);
    let mut settings = DevelopSettings::default();
    assert!(matches!(
        look_store.bind(&mut settings, &look_src),
        Err(LookError::RequiresV2)
    ));
    settings.upgrade_process();
    assert!(matches!(
        look_store.bind(&mut settings, &look_src),
        Err(LookError::RequiresDcp)
    ));
    ProfileStore::for_catalog(&db)
        .bind(&mut settings, &input(), &dcp_src)
        .unwrap();
    let id = look_store.bind(&mut settings, &look_src).unwrap();
    assert_eq!(settings.creative_look, Some(id));
    assert_eq!(look_store.name(id).unwrap(), "Synthetic Look");
    assert_eq!(
        look_store.available().unwrap(),
        vec![(id, "Synthetic Look".into())]
    );
    assert!(look_store.resolve(&settings).unwrap().is_some());

    // Tampered file fails closed with LookError::Changed.
    let stored = dir.path().join("xmp-looks").join(format!("{id}.xmp"));
    let mut bytes = fs::read(&stored).unwrap();
    bytes.push(b' ');
    fs::write(&stored, &bytes).unwrap();
    assert_eq!(look_store.ids().unwrap(), vec![id]);
    assert!(look_store.available().unwrap().is_empty());
    assert!(matches!(
        look_store.resolve(&settings),
        Err(LookError::Changed(bad)) if bad == id
    ));

    // Missing file fails closed with LookError::Missing.
    fs::remove_file(&stored).unwrap();
    assert!(look_store.ids().unwrap().is_empty());
    assert!(matches!(
        look_store.resolve(&settings),
        Err(LookError::Missing(missing)) if missing == id
    ));
}

#[cfg(unix)]
#[test]
fn reject_symlinked_store_and_entries() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("profiles");
    let store = ProfileStore::new(&root);
    let source = dir.path().join("source.dcp");
    fs::write(&source, fixture(true, "Test Camera")).unwrap();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let id = store.bind(&mut settings, &input(), &source).unwrap();
    let entry = root.join(format!("{id}.dcp"));
    fs::remove_file(&entry).unwrap();
    symlink(&source, &entry).unwrap();
    assert!(matches!(
        store.resolve(&settings, &raw(), &source),
        Err(ProfileError::InvalidStore)
    ));
    let redirect = dir.path().join("redirect");
    symlink(root, &redirect).unwrap();
    assert!(matches!(
        ProfileStore::new(redirect).resolve(&settings, &raw(), &source),
        Err(ProfileError::InvalidStore)
    ));
}
