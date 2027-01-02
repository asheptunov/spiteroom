use super::*;
use rpe_core::AiPlate;

#[test]
fn export_validated_original_without_full_plate_allocation_or_directory_setup() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("desktop.rpedb");
    let destination = tmp.path().join("Library.rpedb");
    let original = tmp.path().join("photo.raw");
    fs::write(&original, b"original").unwrap();
    let metadata = fs::metadata(&original).unwrap();
    let root = tmp.path().join("cache");
    let input = Input {
        catalog: &source,
        original: &original,
        frame: 3,
        stamp: (metadata.len(), metadata.modified().ok()),
        lens: true,
        detail: true,
    };
    let size = (5, 3);
    let model = [(42, None)];
    let plate = AiPlate::new(size.0, size.1, (0..15).map(|i| [i, 4, 8]).collect()).unwrap();
    let cached = input.path(&root);
    fs::create_dir_all(cached.parent().unwrap()).unwrap();
    let (key, source_hash) = input.portable_key(&model, size, None).unwrap();
    let mut bytes = key.to_vec();
    denoise_codec::write(&mut bytes, &plate).unwrap();
    fs::write(&cached, &bytes).unwrap();
    let transfer = |model: &[Stamp], cancel| {
        export_attachment(&root, &input, model, size, &destination, cancel)
    };
    let dir = attachment::directory(&destination).unwrap();
    assert!(transfer(&[(43, None)], None).is_err());
    assert!(!dir.exists());
    fs::write(&cached, &bytes[..bytes.len() - 1]).unwrap();
    assert!(transfer(&model, None).is_err());
    assert!(!dir.exists());
    fs::write(&cached, &bytes).unwrap();
    let cancelled = AtomicBool::new(true);
    assert!(transfer(&model, Some(&cancelled)).is_err());
    assert!(!dir.exists());
    let path = transfer(&model, None).unwrap();
    let identity = attachment::Identity {
        source_hash: &source_hash,
        frame: 3,
        lens: true,
        detail: true,
    };
    let mut file = File::open(&path).unwrap();
    assert_eq!(
        &*attachment::read(&mut file, identity, size, 2, 2, None)
            .unwrap()
            .rgb,
        &[[3, 4, 8], [5, 4, 8]]
    );
    assert_eq!(transfer(&model, None).unwrap(), path);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    // A catalog renamed during transfer is prepared for its destination name.
    let new_catalog = tmp.path().join("Renamed.rpedb");
    let renamed = export_attachment(&root, &input, &model, size, &new_catalog, None).unwrap();
    assert_eq!(
        renamed.parent(),
        attachment::directory(&new_catalog).as_deref()
    );
    fs::write(&original, b"modified").unwrap();
    assert!(transfer(&model, None).is_err());
}
