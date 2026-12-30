use std::path::Path;

use rpe_catalog::{Catalog, Flag};
use serde_json::{json, Value};

use super::Agent;
use crate::testing;

/// Four frames of a burst, with sharpness given, and one photo on its own.
fn shoot(dir: &Path, sharpness: [f32; 4]) -> (Agent, Catalog, Vec<i64>) {
    let (path, catalog) = testing::catalog(dir);
    let mut ids = Vec::new();
    let mut saved = serde_json::Map::new();
    for (n, sharp) in sharpness.iter().enumerate() {
        let name = format!("burst{n}.CR3");
        ids.push(testing::add(&catalog, &name, "2026-05-01T10:00:00"));
        let tone = json!({"median": 0.4, "p95": 0.8, "blown": 0.0, "crushed": 0.0});
        saved.insert(
            format!("hash-{name}#0:photo"),
            json!({"sharpness": sharp, "layout": 7, "tone": tone}),
        );
    }
    ids.push(testing::add(&catalog, "single.CR3", "2026-05-01T12:00:00"));
    let folder = crate::folder_for(&path);
    let file = json!({"format": 1, "photos": saved}).to_string();
    crate::write_file(&folder.join("measurements.json"), file.as_bytes()).unwrap();
    (Agent::open(&path).unwrap(), catalog, ids)
}

fn flags(catalog: &Catalog, ids: &[i64]) -> Vec<Flag> {
    let flag = |id: &i64| catalog.get(*id).unwrap().unwrap().cull.flag;
    ids.iter().map(flag).collect()
}

#[test]
fn a_cull_is_only_a_plan_until_it_is_applied() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [50.0, 100.0, 85.0, 30.0]);
    let plan = agent.call("plan_cull", json!({})).unwrap();
    assert_eq!((&plan["picks"], &plan["rejects"]), (&json!(1), &json!(2)));
    assert_eq!(plan["single_photos_not_judged"], 1);
    assert_eq!(flags(&catalog, &ids), [Flag::Unflagged; 5]);

    let done = agent
        .call("apply_plan", json!({"plan_id": plan["plan_id"]}))
        .unwrap();
    use Flag::*;
    let culled = [Reject, Pick, Unflagged, Reject, Unflagged];
    assert_eq!(flags(&catalog, &ids), culled);
    let path = catalog.path().unwrap();
    let kept = std::fs::read_dir(crate::folder_for(path).join("backups"));
    assert_eq!(kept.unwrap().count(), 1);
    // The user's own backups are limited in number, so none is added there.
    let theirs = rpe_catalog::list_backups(path).unwrap();
    assert!(theirs
        .iter()
        .all(|b| b.reason != rpe_catalog::BackupReason::Manual));

    agent
        .call("undo_batch", json!({"batch": done["batch"]}))
        .unwrap();
    assert_eq!(flags(&catalog, &ids), [Unflagged; 5]);
    let again = agent.call("apply_plan", json!({"plan_id": plan["plan_id"]}));
    assert!(again.is_err(), "a plan can't be applied twice");
}

#[test]
fn a_burst_the_user_has_started_on_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [50.0, 100.0, 85.0, 30.0]);
    catalog.set_rating(ids[3], 4).unwrap();
    let plan = agent.call("plan_cull", json!({})).unwrap();
    assert_eq!(plan["changes"], 0);
    assert_eq!(plan["bursts_left_alone_because_already_reviewed"], 1);
}

#[test]
fn organizing_keeps_choices_the_user_has_made() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [1.0; 4]);
    catalog.set_flag(ids[0], Flag::Pick).unwrap();
    let args = json!({"photos": {"name_contains": "BURST"}, "flag": "reject", "add_tag": "test"});
    let plan = agent.call("plan_organize", args).unwrap();
    assert_eq!(plan["changes"], 7);
    assert_eq!(plan["existing_flags_ratings_or_labels_kept"], 1);
}

#[test]
fn a_photo_can_be_left_out_when_applying() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [1.0; 4]);
    let edit = json!({"edits": [{"ids": ids, "name": "Warm", "sliders": {"temperature": 6500}}]});
    let plan = agent.call("plan_edits", edit).unwrap();
    let args = json!({"plan_id": plan["plan_id"], "except_ids": [ids[1]]});
    assert_eq!(agent.call("apply_plan", args).unwrap()["changed"], 4);
    assert!(!catalog.get(ids[1]).unwrap().unwrap().is_edited());
    assert!(catalog.get(ids[2]).unwrap().unwrap().is_edited());
}

#[test]
fn dates_and_unknown_conditions_are_handled() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, ..) = shoot(dir.path(), [1.0; 4]);
    let mut found = |photos: Value| agent.call("find_photos", json!({"photos": photos}));
    let day = json!({"taken_from": "2026-05-01", "taken_until": "2026-05-01"});
    assert_eq!(found(day).unwrap()["found"], 5);
    let noon = json!({"taken_from": "2026-05-01T11:00"});
    assert_eq!(found(noon).unwrap()["found"], 1);
    // A misspelled condition must not silently select everything.
    assert!(found(json!({"rating": 5})).is_err());
}

#[test]
fn a_catalog_in_another_format_is_not_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.rpedb");
    std::fs::write(&path, "").unwrap();
    let error = Agent::open(&path).err().unwrap().to_string();
    assert!(error.contains("matching version"), "{error}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    assert!(Agent::open(&dir.path().join("none.rpedb")).is_err());
}

#[test]
fn the_server_answers_a_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, ..) = shoot(dir.path(), [1.0; 4]);
    let input = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": {"name": "library_overview"}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "delete_photos"}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}),
    ]
    .map(|m| m.to_string())
    .join("\n");
    let mut output = Vec::new();
    crate::mcp::serve(&mut agent, input.as_bytes(), &mut output).unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 5, "the notification gets no reply");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
    // Agents may cut off longer ones.
    assert!(replies[0]["result"]["instructions"].as_str().unwrap().len() <= 2048);
    for tool in replies[1]["result"]["tools"].as_array().unwrap() {
        // Every advertised tool exists: with bad arguments it complains about those.
        let name = tool["name"].as_str().unwrap();
        if let Err(e) = agent.call(name, json!({"bad": 1})) {
            assert!(!e.to_string().contains("no tool called"), "{name}");
        }
    }
    assert_eq!(replies[2]["id"], "a");
    assert_eq!(replies[2]["result"]["isError"], false);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(replies[4]["error"]["code"], -32601);
}

fn brighter(agent: &mut Agent, id: i64, more: Value) -> Value {
    let mut args = json!({"ids": [id], "adjust_by": {"exposure": 0.5}});
    args.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    agent.call("edit_photos", args).unwrap()
}

#[test]
fn edits_carry_on_in_one_version_and_keep_the_users_own() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [1.0; 4]);
    let versions = |id| -> Vec<(String, f32)> {
        let all = catalog.develop_versions(id).unwrap();
        all.into_iter()
            .map(|v| (v.name, v.develop.exposure))
            .collect()
    };
    // Unedited: no version is needed to protect anything.
    brighter(&mut agent, ids[0], json!({}));
    brighter(&mut agent, ids[0], json!({}));
    assert_eq!(versions(ids[0]).len(), 1);
    assert_eq!(versions(ids[0])[0].1, 1.0);

    // Edited by the user: one more version, then the agent stays in it, even
    // in a new session and after the user adjusts it.
    let mut mine = catalog.get(ids[1]).unwrap().unwrap().develop;
    mine.contrast = 20.0;
    catalog.update_develop(ids[1], &mine).unwrap();
    brighter(&mut agent, ids[1], json!({}));
    let mut tweaked = catalog.get(ids[1]).unwrap().unwrap().develop;
    tweaked.shadows = 5.0;
    catalog.update_develop(ids[1], &tweaked).unwrap();
    let mut agent = Agent::open(catalog.path().unwrap()).unwrap();
    brighter(&mut agent, ids[1], json!({}));
    let all = versions(ids[1]);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!((all[0].1, all[1].1), (0.0, 1.0));
    assert_eq!(all[1].0, "Agent edits");
    assert_eq!(catalog.develop_versions(ids[1]).unwrap()[0].develop, mine);

    // Once the user changes a version the agent only borrowed, it is theirs.
    let mut mine = catalog.get(ids[0]).unwrap().unwrap().develop;
    mine.contrast = 20.0;
    catalog.update_develop(ids[0], &mine).unwrap();
    brighter(&mut agent, ids[0], json!({}));
    assert_eq!(versions(ids[0]).len(), 2);
}

#[test]
fn the_user_can_ask_for_the_current_version_or_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [1.0; 4]);
    let mut mine = catalog.get(ids[0]).unwrap().unwrap().develop;
    mine.contrast = 20.0;
    catalog.update_develop(ids[0], &mine).unwrap();
    brighter(&mut agent, ids[0], json!({"version": "current"}));
    let versions = catalog.develop_versions(ids[0]).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].develop.contrast, 20.0);
    assert_eq!(versions[0].develop.exposure, 0.5);
    brighter(
        &mut agent,
        ids[1],
        json!({"version": "new", "name": "Night"}),
    );
    let versions = catalog.develop_versions(ids[1]).unwrap();
    assert_eq!((versions.len(), versions[1].name.as_str()), (2, "Night"));

    // Without a number, undo takes back the latest and then the one before.
    agent.call("undo_batch", json!({})).unwrap();
    assert!(!catalog.get(ids[1]).unwrap().unwrap().is_edited());
    agent.call("undo_batch", json!({})).unwrap();
    assert_eq!(catalog.get(ids[0]).unwrap().unwrap().develop, mine);
    assert!(agent.call("undo_batch", json!({})).is_err());
}

#[test]
fn quick_edits_are_for_a_few_photos() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, ..) = shoot(dir.path(), [1.0; 4]);
    let many: Vec<i64> = (1..=11).collect();
    let args = json!({"ids": many, "sliders": {"exposure": 1}});
    let error = agent.call("edit_photos", args).unwrap_err().to_string();
    assert!(error.contains("plan_edits"), "{error}");
}

#[test]
fn a_cull_points_out_rejects_the_user_has_edited() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, catalog, ids) = shoot(dir.path(), [50.0, 100.0, 85.0, 30.0]);
    let mut mine = catalog.get(ids[0]).unwrap().unwrap().develop;
    mine.contrast = 20.0;
    catalog.update_develop(ids[0], &mine).unwrap();
    let plan = agent.call("plan_cull", json!({})).unwrap();
    let edited = &plan["rejects_the_user_has_edited"]["shown"];
    assert_eq!(*edited, json!([[ids[0], "burst0.CR3"]]));
}

/// A catalog with one tiny photo that can really be developed.
pub(super) fn one_real_photo(dir: &Path) -> (Agent, i64) {
    let (path, catalog) = testing::catalog(dir);
    let file = dir.join("real.dng");
    let samples: Vec<u16> = (0..64 * 32).map(|n| 4000 + n * 12).collect();
    std::fs::write(&file, rpe_core::test_support::mosaic_dng(64, 32, &samples)).unwrap();
    let id = testing::add_file(&catalog, &file);
    let sharing = rpe_catalog::agent_sharing::Sharing { previews: true };
    rpe_catalog::agent_sharing::save(&path, sharing).unwrap();
    (Agent::open(&path).unwrap(), id)
}

pub(super) fn request(agent: &mut Agent, tool: &str, args: Value) -> Value {
    let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let mut output = Vec::new();
    crate::mcp::serve(agent, ask.to_string().as_bytes(), &mut output).unwrap();
    serde_json::from_slice::<Value>(&output).unwrap()["result"].clone()
}

#[test]
fn the_agent_sees_a_photo_with_its_edits() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let mut look = || {
        let answer = request(&mut agent, "view_photos", json!({"ids": [id]}));
        assert_eq!(answer["isError"], false, "{answer}");
        let content = answer["content"].as_array().unwrap().clone();
        assert_eq!(content.len(), 3, "facts, a caption and the picture");
        assert!(!content[0]["text"].as_str().unwrap().contains("jpeg"));
        assert_eq!(content[2]["type"], "image");
        assert_eq!(content[2]["mimeType"], "image/jpeg");
        let jpeg = STANDARD
            .decode(content[2]["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(jpeg[..2], [0xff, 0xd8]);
        agent
            .call(
                "edit_photos",
                json!({"ids": [id], "sliders": {"exposure": -3.0}}),
            )
            .unwrap();
        jpeg
    };
    let before = look();
    assert_ne!(before, look(), "the edit shows");
}

#[test]
fn an_unreadable_photo_is_named_and_the_rest_are_shown() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let lost = testing::add(&agent.catalog, "lost.CR3", "2026-05-01T10:00:00");
    let seen = agent
        .call("view_photos", json!({"ids": [lost, id]}))
        .unwrap();
    let problem = seen["photos"][0]["problem"].as_str().unwrap();
    assert!(problem.contains("couldn't show lost.CR3"), "{problem}");
    assert!(seen["photos"][1]["jpeg"].is_string());
    let many = agent.call("view_photos", json!({"ids": [1, 2, 3, 4, 5, 6, 7]}));
    assert!(many.is_err());
}

#[test]
fn no_picture_is_handed_over_unless_the_user_allows_it() {
    use rpe_catalog::agent_sharing::{save, Sharing};
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let path = dir.path().join("photos.rpedb");
    for allowed in [false, true, false] {
        // Takes effect at once, even while an agent is connected.
        save(&path, Sharing { previews: allowed }).unwrap();
        let answer = request(&mut agent, "view_photos", json!({"ids": [id]}));
        assert_eq!(answer["isError"], !allowed);
        assert_eq!(answer.to_string().contains("image/jpeg"), allowed);
        if !allowed {
            let why = answer["content"][0]["text"].as_str().unwrap();
            assert!(why.contains("in Settings under AI agents"), "{why}");
        }
    }
}

#[test]
fn an_answer_without_photos_is_passed_on_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, ..) = shoot(dir.path(), [1.0; 4]);
    let direct = agent.call("list_batches", json!({})).unwrap();
    let served = request(&mut agent, "list_batches", json!({}));
    let text = served["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), direct);
}

#[test]
fn planned_previews_are_read_only_and_show_each_version() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let before = agent.catalog.get(id).unwrap().unwrap();
    let original = agent.call("view_photos", json!({"ids": [id]})).unwrap();
    let plan = agent
        .call(
            "plan_edits",
            json!({"edits": [
                {"ids": [id], "name": "Dark", "sliders": {"exposure": -2}},
                {"ids": [id], "name": "Light", "sliders": {"exposure": 2}}
            ]}),
        )
        .unwrap();
    let args = json!({"ids": [id], "plan_id": plan["plan_id"]});
    let proposed = agent.call("view_photos", args.clone()).unwrap();
    assert_eq!(proposed["plan_id"], plan["plan_id"]);
    let photos = proposed["photos"].as_array().unwrap();
    assert_eq!(photos.len(), 2);
    assert_eq!(photos[0]["goes_into"], "new version: Dark");
    assert_eq!(photos[1]["goes_into"], "new version: Light");
    assert_ne!(photos[0]["jpeg"], original["photos"][0]["jpeg"]);
    assert_ne!(photos[0]["jpeg"], photos[1]["jpeg"]);
    assert!(photos.iter().all(|p| p["jpeg"].is_string()));
    let served = request(&mut agent, "view_photos", args);
    assert!(served["content"][1]["text"]
        .as_str()
        .unwrap()
        .contains("Dark"));
    assert_eq!(served["content"][2]["type"], "image");
    assert!(served["content"][3]["text"]
        .as_str()
        .unwrap()
        .contains("Light"));
    assert_eq!(served["content"][4]["type"], "image");
    let after = agent.catalog.get(id).unwrap().unwrap();
    assert_eq!(after.develop, before.develop);
    assert_eq!(
        after.versions.active_version_id,
        before.versions.active_version_id
    );
    assert_eq!(agent.catalog.develop_versions(id).unwrap().len(), 1);
    assert!(!agent.folder.join("backups").exists());
    assert_eq!(
        agent.call("list_batches", json!({})).unwrap()["batches"]["shown"],
        json!([])
    );
    assert_eq!(
        agent
            .call("apply_plan", json!({"plan_id": plan["plan_id"]}))
            .unwrap()["changed"],
        2
    );
    let versions = agent.catalog.develop_versions(id).unwrap();
    assert_eq!(versions.len(), 3);
    for (version, preview) in versions[1..].iter().zip(photos) {
        agent
            .catalog
            .select_develop_version(id, version.id)
            .unwrap();
        let saved = agent.call("view_photos", json!({"ids": [id]})).unwrap();
        assert_eq!(preview["jpeg"], saved["photos"][0]["jpeg"]);
    }
    assert!(agent
        .call(
            "view_photos",
            json!({"ids": [id], "plan_id": plan["plan_id"]})
        )
        .is_err());
}

#[test]
fn planned_previews_respect_consent_and_stale_versions() {
    use rpe_catalog::agent_sharing::{save, Sharing};
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let plan = agent
        .call(
            "plan_edits",
            json!({"edits": [
                {"ids": [id], "name": "Dark", "sliders": {"exposure": -2}}
            ]}),
        )
        .unwrap();
    let args = json!({"ids": [id], "plan_id": plan["plan_id"]});
    let path = dir.path().join("photos.rpedb");
    save(&path, Sharing { previews: false }).unwrap();
    assert!(agent
        .call("view_photos", args.clone())
        .unwrap_err()
        .to_string()
        .contains("turned on photo previews"));
    save(&path, Sharing { previews: true }).unwrap();
    let current = agent.call("view_photos", args.clone()).unwrap();
    assert!(current["photos"][0]["jpeg"].is_string());
    let mut updated = agent.catalog.get(id).unwrap().unwrap().develop;
    let original = updated.clone();
    updated.exposure = 0.5;
    agent.catalog.update_develop(id, &updated).unwrap();
    let stale_edit = agent.call("view_photos", args.clone()).unwrap();
    assert!(stale_edit["photos"][0]["jpeg"].is_null());
    agent.catalog.update_develop(id, &original).unwrap();
    agent.catalog.create_develop_version(id).unwrap();
    let stale = agent.call("view_photos", args).unwrap();
    assert!(stale["photos"][0]["jpeg"].is_null());
    assert!(stale["photos"][0]["problem"]
        .as_str()
        .unwrap()
        .contains("changed since this was planned"));
}

#[test]
fn planned_previews_reject_other_photos_non_edit_plans_and_too_many_variants() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let other = testing::add(&agent.catalog, "other.CR3", "2026-05-01T10:00:00");
    let edit = json!({"ids": [id], "name": "Dark", "sliders": {"exposure": -2}});
    let plan = agent
        .call("plan_edits", json!({"edits": [edit.clone()]}))
        .unwrap();
    assert!(agent
        .call(
            "view_photos",
            json!({"ids": [other], "plan_id": plan["plan_id"]})
        )
        .is_err());
    let plan = agent
        .call("plan_organize", json!({"photos": {}, "rating": 4}))
        .unwrap();
    assert!(agent
        .call(
            "view_photos",
            json!({"ids": [id], "plan_id": plan["plan_id"]})
        )
        .is_err());
    let plan = agent
        .call("plan_edits", json!({"edits": vec![edit; 7]}))
        .unwrap();
    assert!(agent
        .call(
            "view_photos",
            json!({"ids": [id], "plan_id": plan["plan_id"]})
        )
        .is_err());
}
