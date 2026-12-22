use super::*;
use crate::SystemBackend;

fn copy(src: &Path, dir: &Path) -> Landed {
    let hash = hash_file(src).unwrap();
    let size = fs::metadata(src).unwrap().len();
    copy_into(src, dir, size, &hash, &SystemBackend).unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_taken_name_is_suffixed_and_identical_bytes_are_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a.arw");
    fs::write(&src, b"the bytes").unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("a.arw"), b"different").unwrap();

    let Landed::Created(file) = copy(&src, &dest) else {
        panic!("different bytes must not be reused")
    };
    assert_eq!(file.path(), dest.join("a-1.arw"));
    file.keep();
    drop(file);

    match copy(&src, &dest) {
        Landed::Existing(path) => assert_eq!(path, dest.join("a-1.arw")),
        Landed::Created(_) => panic!("identical bytes should be reused"),
    }
    assert_eq!(listing(&dest), ["a-1.arw", "a.arw"], "no staging folder");
    assert_eq!(fs::read(dest.join("a.arw")).unwrap(), b"different");
}

#[test]
fn an_unkept_file_is_removed_unless_someone_replaced_it() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a.arw");
    fs::write(&src, b"the bytes").unwrap();
    let dest = tmp.path().join("dest");

    drop(copy(&src, &dest));
    assert!(listing(&dest).is_empty());

    let landed = copy(&src, &dest);
    fs::write(dest.join("a.arw"), b"not ours").unwrap();
    drop(landed);
    assert_eq!(fs::read(dest.join("a.arw")).unwrap(), b"not ours");
}

/// Cameras mark protected photos read-only, and Windows copies that along.
#[test]
fn a_write_protected_photo_copies_and_cleans_up() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a.arw");
    fs::write(&src, b"the bytes").unwrap();
    let mut permissions = fs::metadata(&src).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&src, permissions).unwrap();
    let dest = tmp.path().join("dest");
    let landed = copy(&src, &dest);
    assert!(fs::metadata(&src).unwrap().permissions().readonly());
    drop(landed);
    assert!(listing(&dest).is_empty());
    make_writable(&src).unwrap(); // let the temp folder go
}

#[test]
fn names_without_an_extension_still_get_suffixes() {
    let all = |f: &str| {
        let (stem, ext) = split_name(f);
        names(stem, ext).take(2).collect::<Vec<_>>()
    };
    assert_eq!(all("a.b.arw"), ["a.b.arw", "a.b-1.arw"]);
    assert_eq!(all("photo"), ["photo", "photo-1"]);
    assert_eq!(all(".hidden"), [".hidden", ".hidden-1"]);
}
