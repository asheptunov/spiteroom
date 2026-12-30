//! Tools that do what the user asked for right away.

use rpe_catalog::app_link::{self, Request, Showing};
use rpe_catalog::{compatibility, v2_choice, Flag};
use rpe_core::ProcessVersion;
use serde_json::{json, Value};

use super::Agent;
use crate::testing;

fn two_photos(dir: &std::path::Path) -> (Agent, rpe_catalog::Catalog, [i64; 2]) {
    let (path, catalog) = testing::catalog(dir);
    let add = |name| testing::add(&catalog, name, "2026-05-01T10:00:00");
    let ids = [add("a.CR3"), add("b.CR3")];
    (Agent::open(&path).unwrap(), catalog, ids)
}

#[test]
fn an_edit_after_an_undo_stays_in_the_same_version() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = two_photos(dir.path());
    let mut edit = |amount: f32| {
        let args = json!({"ids": [ids[0]], "adjust_by": {"saturation": amount}});
        agent.call("edit_photos", args).unwrap();
    };
    edit(-18.0);
    edit(22.0);
    agent.call("undo_batch", json!({})).unwrap();
    let args = json!({"ids": [ids[0]], "adjust_by": {"saturation": 11}});
    agent.call("edit_photos", args).unwrap();
    let versions = catalog.develop_versions(ids[0]).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].develop.saturation, -7.0);
}

#[test]
fn v2_waits_for_the_user_before_it_updates_the_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = two_photos(dir.path());
    let mut mine = catalog.get(ids[1]).unwrap().unwrap().develop;
    mine.contrast = 20.0;
    catalog.update_develop(ids[1], &mine).unwrap();
    let everything = json!({"photos": {}});
    let error = agent.call("use_v2", everything).unwrap_err().to_string();
    assert!(error.contains("Nothing has changed yet"), "{error}");
    assert!(!compatibility::has_stored_v2(&catalog).unwrap());

    let agreed = json!({"photos": {}, "upgrade_catalog": true});
    let done = agent.call("use_v2", agreed).unwrap();
    assert_eq!(done["changed"], 1);
    assert_eq!(done["photos_without_edits_switched"], 1);
    assert_eq!(v2_choice::read(&catalog).unwrap(), Some(true));
    let photo = |id| catalog.get(id).unwrap().unwrap();
    for id in ids {
        assert_eq!(photo(id).develop.process_version, ProcessVersion::V2);
    }
    // The unedited photo needs no second version. The user's edit is kept.
    assert_eq!(catalog.develop_versions(ids[0]).unwrap().len(), 1);
    let versions = catalog.develop_versions(ids[1]).unwrap();
    assert_eq!((versions.len(), versions[1].name.as_str()), (2, "V2"));
    assert_eq!(versions[0].develop, mine);
    assert_eq!(versions[1].develop.contrast, 20.0);

    let again = agent.call("use_v2", json!({"photos": {}})).unwrap();
    assert_eq!(again["already_on_v2"], 2);
    // The agent can carry on where V2 left off, and go back to the first version.
    let edit = json!({"ids": ids, "sliders": {"exposure": 1}});
    agent.call("edit_photos", edit).unwrap();
    assert_eq!(catalog.develop_versions(ids[1]).unwrap().len(), 2);
    let back = json!({"id": ids[1], "name": versions[0].name});
    let listed = agent.call("show_version", back).unwrap();
    assert_eq!(listed["versions"][0]["shown"], true);
    assert_eq!(photo(ids[1]).develop, mine);
    let missing = json!({"id": ids[1], "name": "nope"});
    assert!(agent.call("show_version", missing).is_err());
}

#[test]
fn marks_the_user_asks_for_replace_older_ones_and_can_be_undone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = two_photos(dir.path());
    catalog.set_rating(ids[0], 2).unwrap();
    let args = json!({"ids": [ids[0]], "rating": 5, "flag": "pick"});
    agent.call("mark_photos", args).unwrap();
    let cull = || catalog.get(ids[0]).unwrap().unwrap().cull;
    assert_eq!((cull().rating, cull().flag), (5, Flag::Pick));
    agent.call("undo_batch", json!({})).unwrap();
    assert_eq!((cull().rating, cull().flag), (2, Flag::Unflagged));
    assert!(agent.call("mark_photos", json!({"ids": ids})).is_err());
}

#[test]
fn a_request_without_photos_means_the_one_on_screen() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = two_photos(dir.path());
    let path = catalog.path().unwrap().to_owned();
    let app = std::thread::spawn(move || {
        let mut asked = Vec::new();
        while asked.len() < 3 {
            for (to, request) in app_link::take(&path) {
                let problem = matches!(&request, Request::Command(c) if c == "undo")
                    .then(|| "There is nothing to undo".to_string());
                let showing = Showing {
                    open: Some(ids[1]),
                    problem,
                    ..Default::default()
                };
                app_link::answer(&to, &showing).unwrap();
                asked.push(request);
            }
        }
        asked
    });
    agent.call("mark_photos", json!({"rating": 4})).unwrap();
    assert_eq!(catalog.get(ids[1]).unwrap().unwrap().cull.rating, 4);
    let panel = json!({"command": "open_panel", "panel": "histogram"});
    agent.call("app_command", panel).unwrap();
    let error = agent.call("app_command", json!({"command": "undo"}));
    assert_eq!(error.unwrap_err().to_string(), "There is nothing to undo");
    let histogram = Request::Panel {
        name: "histogram".into(),
        open: true,
    };
    assert_eq!(
        app.join().unwrap(),
        [Request::State, histogram, Request::Command("undo".into())]
    );
}

#[test]
fn looking_through_photos_needs_consent_and_comes_in_pages() {
    use rpe_catalog::agent_sharing::{save, Sharing};
    let dir = tempfile::tempdir().unwrap();
    let (path, catalog) = testing::catalog(dir.path());
    let file = dir.path().join("real.dng");
    let samples: Vec<u16> = (0..64 * 32).map(|n| 4000 + n * 12).collect();
    std::fs::write(&file, rpe_core::test_support::mosaic_dng(64, 32, &samples)).unwrap();
    testing::add_file(&catalog, &file);
    for n in 0..40 {
        testing::add(&catalog, &format!("lost{n}.CR3"), "2026-05-02T10:00:00");
    }
    let mut agent = Agent::open(&path).unwrap();
    let error = agent.call("browse_photos", json!({})).unwrap_err();
    assert!(error.to_string().contains("hasn't turned on"));
    save(&path, Sharing { previews: true }).unwrap();
    let page: Value = agent.call("browse_photos", json!({})).unwrap();
    assert!(
        page["photos"][0]["jpeg"].is_string(),
        "{}",
        page["photos"][0]
    );
    assert_eq!(
        (&page["found"], &page["next_offset"]),
        (&json!(41), &json!(40))
    );
    let rest = agent.call("browse_photos", json!({"offset": 40})).unwrap();
    assert_eq!(rest["photos"].as_array().unwrap().len(), 1);
    assert!(rest["next_offset"].is_null());
}

#[test]
fn export_uses_the_open_app_and_status_does_not_resubmit() {
    use rpe_catalog::app_link::{ExportReport, ExportState};
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = two_photos(dir.path());
    let path = catalog.path().unwrap().to_owned();
    let app = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut asked = vec![];
        while asked.len() < 4 {
            assert!(start.elapsed().as_secs() < 15);
            for (to, request) in app_link::take(&path) {
                let showing = Showing {
                    open: Some(ids[0]),
                    export: Some(ExportReport {
                        export_id: "sample".into(),
                        state: if asked.len() < 2 {
                            ExportState::AwaitingApproval
                        } else {
                            ExportState::Finished
                        },
                        exported: usize::from(asked.len() >= 2),
                        failed: 0,
                        files: vec![],
                        errors: vec![],
                    }),
                    ..Default::default()
                };
                app_link::answer(&to, &showing).unwrap();
                asked.push(request);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        asked
    });
    let out = agent
        .call("export_photos", json!({"subfolder":"Prints"}))
        .unwrap();
    assert_eq!(out["state"], "awaiting_approval");
    let done = agent
        .call("export_status", json!({"export_id":out["export_id"]}))
        .unwrap();
    assert_eq!(done["exported"], 1);
    assert!(agent
        .call("export_status", json!({"export_id":"old"}))
        .is_err());
    assert_eq!(
        app.join().unwrap(),
        [
            Request::State,
            Request::Export {
                ids: vec![ids[0]],
                folder: None,
                subfolder: Some("Prints".into())
            },
            Request::State,
            Request::State
        ]
    );
    assert!(agent
        .call("export_photos", json!({"ids":ids,"replace":true}))
        .is_err());
}

#[test]
fn grid_previews_follow_the_visible_order_and_never_fall_back_to_the_catalog() {
    use rpe_catalog::{
        agent_sharing::{save, Sharing},
        app_link::Screen,
    };
    let dir = tempfile::tempdir().unwrap();
    let (path, catalog) = testing::catalog(dir.path());
    let file = dir.path().join("frame.dng");
    let samples: Vec<u16> = (0..64 * 32).map(|n| 4000 + n * 12).collect();
    std::fs::write(&file, rpe_core::test_support::mosaic_dng(64, 32, &samples)).unwrap();
    let first = testing::add_file(&catalog, &file);
    let other = testing::add(&catalog, "missing.ARW", "2026-05-02T10:00:00");
    testing::add(&catalog, "hidden.ARW", "2026-05-02T10:00:01");
    let mut agent = Agent::open(&path).unwrap();
    assert!(agent
        .call("view_grid", json!({}))
        .unwrap_err()
        .to_string()
        .contains("hasn't turned on"));
    let respond = |view: &str, order: Vec<i64>| {
        let path = path.clone();
        let state = Showing {
            screen: Some(Screen {
                new_ui: true,
                view: view.into(),
                ..Default::default()
            }),
            on_screen: order,
            selected: vec![first],
            ..Default::default()
        };
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            loop {
                if let Some((to, request)) = app_link::take(&path).pop() {
                    assert_eq!(request, Request::State);
                    app_link::answer(&to, &state).unwrap();
                    break;
                }
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
    };
    let app = respond("grid", vec![other, first]);
    let look = agent.call("show_in_app", json!({"action":"look"})).unwrap();
    app.join().unwrap();
    assert_eq!(look["screen"]["view"], "grid");
    assert_eq!(look["selected"]["shown"][0][0], first);
    assert!(!look.to_string().contains("jpeg"));
    save(&path, Sharing { previews: true }).unwrap();
    for (order, offset, expected) in [
        (vec![other, first], 0, vec![other, first]),
        (vec![other, first], 1, vec![first]),
        (vec![], 0, vec![]),
    ] {
        let app = respond("grid", order);
        let out = agent.call("view_grid", json!({"offset":offset})).unwrap();
        app.join().unwrap();
        let photos = out["photos"].as_array().unwrap();
        assert_eq!(
            photos
                .iter()
                .map(|p| p["id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        if let Some(photo) = photos.last() {
            assert!(photo["jpeg"].is_string());
        }
    }
    let app = respond("photo", vec![first]);
    assert!(agent.call("view_grid", json!({})).is_err());
    app.join().unwrap();
}

#[test]
fn configure_grid_reads_replaces_and_clears_filters() {
    use rpe_catalog::app_link::{GridOptions, GridState, Screen};
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, _) = two_photos(dir.path());
    let path = catalog.path().unwrap().to_owned();
    let app = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut asked = Vec::new();
        while asked.len() < 3 {
            for (to, request) in app_link::take(&path) {
                let options = match &request {
                    Request::State => GridOptions::default(),
                    Request::ConfigureGrid(options) => options.clone(),
                    _ => panic!("unexpected request"),
                };
                let grid = GridState {
                    options,
                    matching: 0,
                    scope: "album".into(),
                };
                let reply = Showing {
                    screen: Some(Screen {
                        grid: Some(grid),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                app_link::answer(&to, &reply).unwrap();
                asked.push(request);
            }
            assert!(start.elapsed().as_secs() < 12);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        asked
    });
    assert_eq!(
        agent.call("configure_grid", json!({})).unwrap()["scope"],
        "album"
    );
    let set = json!({"filter":{"stars":4,"flag":"pick"},"order":"desc"});
    let state = agent.call("configure_grid", set).unwrap();
    assert_eq!(state["options"]["filter"]["stars"], 4);
    assert_eq!(state["options"]["order"], "desc");
    agent.call("configure_grid", json!({"filter":{}})).unwrap();
    let requests = app.join().unwrap();
    assert_eq!(requests[0], Request::State);
    assert!(
        matches!(&requests[2], Request::ConfigureGrid(o) if o.filter==Some(Default::default()))
    );
    assert!(agent
        .call("configure_grid", json!({"filter":{"typo":1}}))
        .is_err());
}
