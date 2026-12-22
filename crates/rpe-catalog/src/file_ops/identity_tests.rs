use super::*;
use IdentityMatch::{Different, Same, Uncertain};

fn identity(id_stable: bool, sha256: Option<&str>) -> FileIdentity {
    FileIdentity {
        volume: 7,
        file_id: Some("a1".into()),
        id_stable,
        size: 100,
        modified_ns: Some(5),
        sha256: sha256.map(str::to_owned),
    }
}

#[test]
fn a_lasting_id_decides_which_file_it_is() {
    let recorded = identity(true, Some("h"));
    let current = identity(true, None);
    assert_eq!(recorded.compare(&current), Same);

    let mut other = current.clone();
    other.file_id = Some("b2".into());
    assert_eq!(recorded.compare(&other), Different);
    other.sha256 = Some("h".into());
    assert_eq!(recorded.compare(&other), Uncertain, "an identical copy");
    other.sha256 = Some("x".into());
    assert_eq!(recorded.compare(&other), Different);
}

#[test]
fn an_edit_in_place_is_uncertain_and_a_new_date_alone_is_settled_by_the_hash() {
    let recorded = identity(true, Some("h"));
    let mut current = identity(true, None);
    current.modified_ns = Some(6);
    assert_eq!(recorded.compare(&current), Uncertain);
    current.sha256 = Some("h".into());
    assert_eq!(recorded.compare(&current), Same);
    current.sha256 = Some("x".into());
    assert_eq!(recorded.compare(&current), Uncertain);

    let mut undated = identity(true, None);
    undated.modified_ns = None;
    assert_eq!(undated.compare(&undated), Uncertain, "no date to compare");
}

#[test]
fn without_a_lasting_id_only_contents_confirm_a_match() {
    // exFAT and FAT: equal ids, sizes and dates prove nothing.
    let recorded = identity(false, Some("h"));
    let mut current = identity(false, None);
    assert_eq!(recorded.compare(&current), Uncertain);
    current.file_id = Some("b2".into());
    current.sha256 = Some("h".into());
    assert_eq!(recorded.compare(&current), Same, "ids may change on rename");
    current.sha256 = Some("x".into());
    assert_eq!(recorded.compare(&current), Different);
    current.sha256 = None;
    current.size = 101;
    assert_eq!(recorded.compare(&current), Different);
}

#[test]
fn a_renumbered_volume_falls_back_to_contents() {
    let recorded = identity(true, Some("h"));
    let mut current = identity(true, None);
    current.volume = 8;
    assert_eq!(recorded.compare(&current), Uncertain);
    current.sha256 = Some("h".into());
    assert_eq!(recorded.compare(&current), Same);
}

#[test]
fn recheck_reads_contents_when_the_drive_has_no_lasting_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.arw");
    std::fs::write(&path, b"photo").unwrap();
    let mut recorded = FileIdentity::read_with_hash(&path).unwrap();
    recorded.id_stable = false;
    let quick = |r: &FileIdentity| r.recheck(&path, CheckDepth::Quick).unwrap();
    assert!(quick(&recorded).is_same());

    std::fs::write(&path, b"other").unwrap();
    assert_eq!(quick(&recorded), Recheck::Present(Different));

    recorded.sha256 = None;
    assert_eq!(quick(&recorded), Recheck::Present(Uncertain));
}

#[test]
fn another_volume_at_the_same_path_is_unreachable_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.arw");
    std::fs::write(&path, b"photo").unwrap();
    let mut recorded = FileIdentity::read(&path).unwrap();
    recorded.volume ^= 1;
    std::fs::remove_file(&path).unwrap();
    let expected = if sys::VOLUME_IDS_PERSIST {
        Recheck::Unreachable
    } else {
        Recheck::Missing
    };
    assert_eq!(
        recorded.recheck(&path, CheckDepth::Quick).unwrap(),
        expected
    );
}

#[test]
fn hashing_fails_if_the_file_changes_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.arw");
    std::fs::write(&path, b"photo").unwrap();
    let result = FileIdentity::hash_with(&path, |path| {
        let hash = hash_file(path)?;
        std::fs::write(path, b"longer contents")?;
        Ok(hash)
    });
    assert!(result.unwrap_err().to_string().contains("changed while"));
}

#[test]
fn dates_before_1970_are_kept() {
    let early = UNIX_EPOCH - std::time::Duration::from_nanos(300);
    assert_eq!(unix_nanos(early), Some(-300));
}
