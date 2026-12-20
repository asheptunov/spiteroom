//! A standalone profile and a metadata-only DNG, both built from scratch.
use rpe_catalog::dcp::{ProfileError, ProfileStore};
use rpe_core::{
    dcp::{CameraInput, CameraWhite},
    DecodedRaw, DevelopSettings, Profile,
};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn fixture(dcp: bool, model: &str) -> Vec<u8> {
    let mut tags: Vec<(u16, u16, Vec<u8>)> = vec![(50708, 2, format!("{model}\0").into_bytes())];
    let rationals = |n: &[u32]| {
        n.iter()
            .flat_map(|&x| [x, 1])
            .flat_map(u32::to_le_bytes)
            .collect()
    };
    if dcp {
        tags.extend([
            (50721, 10, rationals(&[1, 0, 0, 0, 1, 0, 0, 0, 1])),
            (50778, 3, 21u16.to_le_bytes().to_vec()),
            (50936, 2, b"Test Profile\0".to_vec()),
        ]);
    } else {
        tags.extend([
            (50706, 1, vec![1, 4, 0, 0]),
            (50728, 5, rationals(&[1, 1, 1])),
        ]);
    }
    tags.sort_by_key(|(k, _, _)| *k);
    let mut bytes = if dcp { *b"IIRC" } else { *b"II*\0" }.to_vec();
    bytes.extend(8u32.to_le_bytes());
    bytes.extend((tags.len() as u16).to_le_bytes());
    let start = 14 + tags.len() * 12;
    let mut tail = Vec::new();
    for (tag, ty, mut data) in tags {
        let size = match ty {
            3 => 2,
            5 | 10 => 8,
            _ => 1,
        };
        bytes.extend(tag.to_le_bytes());
        bytes.extend(ty.to_le_bytes());
        bytes.extend(((data.len() / size) as u32).to_le_bytes());
        if data.len() <= 4 {
            data.resize(4, 0);
            bytes.extend(data);
        } else {
            bytes.extend(((start + tail.len()) as u32).to_le_bytes());
            tail.extend(data);
        }
    }
    bytes.extend([0; 4]);
    bytes.extend(tail);
    bytes
}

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
