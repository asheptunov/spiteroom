use super::*;
use crate::pixels::Tone;
use crate::testing::asset;

fn measured(rows: &[(AssetId, f32, u64)]) -> HashMap<AssetId, Measurement> {
    let tone = Tone {
        median: 0.4,
        p95: 0.8,
        blown: 0.0,
        crushed: 0.0,
    };
    rows.iter()
        .map(|&(id, sharpness, layout)| {
            (
                id,
                Measurement {
                    sharpness,
                    layout,
                    tone,
                },
            )
        })
        .collect()
}

fn burst(n: i64) -> Vec<Asset> {
    (1..=n)
        .map(|i| asset(i, &format!("{i}.CR3"), "2026-05-01T10:00:00"))
        .collect()
}

fn verdicts(assets: &[Asset], rows: &[(AssetId, f32, u64)], options: Options) -> Vec<Verdict> {
    let frames: Vec<&Asset> = assets.iter().collect();
    match judge(&frames, &measured(rows), options) {
        Outcome::Judged(v) => v,
        other => panic!("expected verdicts, got {other:?}"),
    }
}

#[test]
fn bursts_split_on_a_pause_and_leave_out_single_photos() {
    let photos = [
        asset(1, "a.CR3", "2026-05-01T10:00:00"),
        asset(2, "b.CR3", "2026-05-01T10:00:01"),
        asset(3, "c.CR3", "2026-05-01T10:00:05"),
        asset(4, "d.CR3", "2026-05-01T10:01:00"),
        asset(5, "e.CR3", "2026-05-01T10:01:00"),
    ];
    let all: Vec<&Asset> = photos.iter().collect();
    let ids: Vec<Vec<i64>> = bursts(&all, 1.0)
        .iter()
        .map(|b| b.iter().map(|a| a.id).collect())
        .collect();
    assert_eq!(ids, [vec![1, 2], vec![4, 5]]);
}

#[test]
fn photos_without_a_time_are_not_a_burst() {
    let mut photos = burst(2);
    for p in &mut photos {
        p.captured_at = None;
    }
    let all: Vec<&Asset> = photos.iter().collect();
    assert!(bursts(&all, 1.0).is_empty());
}

#[test]
fn another_camera_shooting_at_once_is_a_separate_burst() {
    let mut photos = burst(4);
    photos[1].metadata.model = "R5".into();
    photos[3].metadata.model = "R5".into();
    let all: Vec<&Asset> = photos.iter().collect();
    assert_eq!(bursts(&all, 1.0).len(), 2);
}

#[test]
fn the_sharpest_is_picked_and_only_soft_frames_are_rejected() {
    let rows = [(1, 40.0, 0), (2, 100.0, 0), (3, 80.0, 0)];
    let v = verdicts(&burst(3), &rows, Options::default());
    let got: Vec<_> = v.iter().map(|v| (v.id, v.flag)).collect();
    assert_eq!(
        got,
        [(2, Flag::Pick), (3, Flag::Unflagged), (1, Flag::Reject)]
    );
}

#[test]
fn a_differently_framed_photo_is_never_rejected() {
    let rows = [(1, 100.0, 0), (2, 5.0, u64::MAX)];
    let options = Options {
        keep_best: Some(1),
        ..Default::default()
    };
    assert_eq!(verdicts(&burst(2), &rows, options)[1].flag, Flag::Unflagged);
}

#[test]
fn a_close_call_says_so() {
    let v = verdicts(
        &burst(2),
        &[(1, 100.0, 0), (2, 97.0, 0)],
        Options::default(),
    );
    assert!(v[0].reason.contains("close call"), "{}", v[0].reason);
}

#[test]
fn an_unmeasured_frame_stops_the_whole_burst() {
    let photos = burst(2);
    let frames: Vec<&Asset> = photos.iter().collect();
    let outcome = judge(&frames, &measured(&[(1, 1.0, 0)]), Options::default());
    assert_eq!(outcome, Outcome::NotMeasured);
}

#[test]
fn thinning_keeps_the_best_few_and_rejects_the_rest() {
    let rows = [(1, 97.0, 0), (2, 100.0, 0), (3, 99.0, 0), (4, 98.0, 0)];
    let options = Options {
        keep_best: Some(2),
        ..Default::default()
    };
    let got: Vec<_> = verdicts(&burst(4), &rows, options)
        .iter()
        .map(|v| (v.id, v.flag))
        .collect();
    use Flag::*;
    assert_eq!(got, [(2, Pick), (3, Unflagged), (4, Reject), (1, Reject)]);
}

#[test]
fn a_burst_that_moves_to_another_view_is_judged_as_two() {
    let photos = burst(5);
    let frames: Vec<&Asset> = photos.iter().collect();
    let rows = [
        (1, 90.0, 0),
        (2, 80.0, 1),
        (3, 50.0, 0xffff),
        (4, 60.0, 0xfffe),
        (5, 55.0, 0xffff),
    ];
    let measured = measured(&rows);
    let views = scenes(&frames, &measured).unwrap();
    let ids: Vec<Vec<i64>> = views
        .iter()
        .map(|v| v.iter().map(|a| a.id).collect())
        .collect();
    assert_eq!(ids, [vec![1, 2], vec![3, 4, 5]]);
    let Outcome::Judged(second) = judge(&views[1], &measured, Options::default()) else {
        panic!("not judged");
    };
    assert_eq!((second[0].id, second[0].flag), (4, Flag::Pick));
    assert!(scenes(&frames, &HashMap::new()).is_none());
}

#[test]
fn bursts_compare_instants_when_the_camera_records_an_offset() {
    let photos = [
        asset(1, "a.ARW", "2026-08-09T08:12:47-06:00"),
        asset(2, "b.ARW", "2026-08-09T08:12:47.5-06:00"),
        asset(3, "c.ARW", "2026-08-09T14:12:48Z"),
        asset(4, "d.ARW", "2026-08-09T08:12:47-07:00"),
        asset(5, "e.ARW", "2026-08-09T14:12:47"),
    ];
    let all: Vec<_> = photos.iter().rev().collect();
    let groups = bursts(&all, 1.0);
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].iter().map(|a| a.id).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}
