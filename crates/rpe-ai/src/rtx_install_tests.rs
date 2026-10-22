use super::*;
use std::io::Cursor;
const TEST: ModelSpec = ModelSpec {
    name: "test-runtime.dll",
    url: "",
    bytes: 3,
    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    side: 1,
    mean: [0.0; 3],
    std: [1.0; 3],
};

#[test]
fn failed_extraction_or_cancellation_preserves_the_installed_file_and_cleans_partials() {
    let dir = tempfile::tempdir().unwrap();
    let installed = dir.path().join(TEST.name);
    fs::write(&installed, b"old").unwrap();
    for data in [b"bad".as_slice(), b"abcd".as_slice(), b"a".as_slice()] {
        assert!(copy_verified(&mut Cursor::new(data), dir.path(), &TEST, &mut || false).is_err());
        assert_eq!(fs::read(&installed).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    assert!(copy_verified(&mut Cursor::new(b"abc"), dir.path(), &TEST, &mut || true).is_err());
    assert_eq!(fs::read(&installed).unwrap(), b"old");
    copy_verified(&mut Cursor::new(b"abc"), dir.path(), &TEST, &mut || false).unwrap();
    assert_eq!(fs::read(&installed).unwrap(), b"abc");
}

#[test]
fn archive_paths_are_not_used_as_destination_paths_and_dll_sizes_are_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("bad.zip");
    let destination = dir.path().join("runtime");
    fs::create_dir(&destination).unwrap();
    let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
    writer
        .start_file(
            "../../outside.dll",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    writer.write_all(b"bad").unwrap();
    writer
        .start_file("onnxruntime.dll", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"not a runtime").unwrap();
    writer.finish().unwrap();
    assert!(extract(&archive, &destination, &mut || false).is_err());
    assert!(!dir.path().join("outside.dll").exists());
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}
