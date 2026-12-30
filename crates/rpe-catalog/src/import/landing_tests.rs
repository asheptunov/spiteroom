use super::*;
use crate::import::{hash_file, RollPolicy};

fn plan() -> ProbePlan {
    ProbePlan::add(RollPolicy::Unpack)
}

fn copy(src: &Path, dir: &Path, plan: &ProbePlan) -> Landed {
    copy_into(src, dir, &hash_file(src).unwrap(), plan).unwrap()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn source(dir: &Path) -> PathBuf {
    let src = dir.join("a.arw");
    fs::write(&src, b"the bytes").unwrap();
    src
}

#[test]
fn a_taken_name_is_suffixed_and_identical_bytes_are_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source(tmp.path());
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("a.arw"), b"different").unwrap();

    let plan = plan();
    let Landed::Created(file) = copy(&src, &dest, &plan) else {
        panic!("different bytes must not be reused")
    };
    assert_eq!(file.path(), dest.join("a-1.arw"));
    file.keep();
    drop(file);

    // An existing file is never this import's to clean up.
    match copy(&src, &dest, &plan) {
        Landed::Existing(path) => assert_eq!(path, dest.join("a-1.arw")),
        Landed::Created(_) => panic!("identical bytes should be reused"),
    }
    assert_eq!(listing(&dest), ["a-1.arw", "a.arw"], "no private file");
    assert_eq!(fs::read(dest.join("a.arw")).unwrap(), b"different");
    assert!(plan.left_behind.take().is_empty());
}

#[test]
fn an_unkept_file_is_removed_and_an_edited_one_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source(tmp.path());
    let dest = tmp.path().join("dest");
    let plan = plan();

    drop(copy(&src, &dest, &plan));
    assert!(listing(&dest).is_empty());
    assert!(plan.left_behind.take().is_empty());

    let landed = copy(&src, &dest, &plan);
    let path = dest.join("a.arw");
    fs::remove_file(&path).unwrap();
    drop(landed);
    assert!(plan.left_behind.take().is_empty(), "already gone");

    let landed = copy(&src, &dest, &plan);
    fs::write(&path, b"edited").unwrap();
    drop(landed);
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    // Without lasting file ids, an edit looks like another file.
    if cfg!(windows) {
        assert_eq!(plan.left_behind.take()[0].0, path);
    }
}

/// Cameras mark protected photos read-only, and Windows copies that along.
#[test]
fn a_write_protected_photo_copies_and_cleans_up() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source(tmp.path());
    let mut permissions = fs::metadata(&src).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&src, permissions).unwrap();
    let dest = tmp.path().join("dest");
    let plan = plan();
    let landed = copy(&src, &dest, &plan);
    assert!(fs::metadata(&src).unwrap().permissions().readonly());
    drop(landed);
    assert!(listing(&dest).is_empty());
    copy_into(&src, &dest, "another hash", &plan)
        .map(drop)
        .unwrap_err();
    assert!(listing(&dest).is_empty(), "the private file is gone too");
    make_writable(&src).unwrap(); // let the temp folder go
}

#[test]
fn unfinished_files_and_folders_are_recognised() {
    let tmp = tempfile::tempdir().unwrap();
    let pending = start(tmp.path(), &ProbePlan::add(crate::RollPolicy::First)).unwrap();
    assert!(is_private(pending.path().file_name().unwrap()));
    assert!(is_private(OsStr::new(".spiteroom-import-1-0")));
    assert!(!is_private(OsStr::new("spiteroom.arw")));
}
