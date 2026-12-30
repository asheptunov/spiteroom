use super::*;
use crate::{mcp, testing};
use rpe_catalog::app_link::{self, Screen, Showing, VersionComparison};

fn mcp_call(agent: &mut Agent, name: &str, args: Value) -> Value {
    let message = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params": {
        "name":name, "arguments":args,
    }});
    let input = message.to_string();
    let mut output = Vec::new();
    mcp::serve(agent, input.as_bytes(), &mut output).unwrap();
    let reply: Value = serde_json::from_slice(&output).unwrap();
    reply["result"].clone()
}

#[test]
fn compare_versions_opens_reports_and_closes_without_selecting_an_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (path, catalog) = testing::catalog(dir.path());
    let id = testing::add(&catalog, "a.CR3", "2026-05-01T10:00:00");
    let other = testing::add(&catalog, "b.CR3", "2026-05-01T10:00:00");
    let primary = catalog.active_develop_version(id).unwrap().id;
    let alternative = catalog.create_develop_version(id).unwrap().id;
    let foreign = catalog.active_develop_version(other).unwrap().id;
    let versions = [primary, alternative];
    let active = catalog.active_develop_version(id).unwrap();
    let mut agent = Agent::open(&path).unwrap();

    for (bad_id, bad_versions, expected) in [
        (id, [primary, primary], "two different versions"),
        (id, [primary, foreign], "does not belong"),
        (id, [primary, i64::MAX], "does not belong"),
        (i64::MAX, versions, "no photo"),
    ] {
        let invalid = mcp_call(
            &mut agent,
            "compare_versions",
            json!({
                "action":"open", "id":bad_id, "versions":bad_versions
            }),
        );
        assert_eq!(invalid["isError"], true);
        assert!(invalid["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(expected));
    }
    assert!(app_link::take(&path).is_empty());
    let inspect = agent.call("inspect_photos", json!({"ids":[id]})).unwrap();
    let details = inspect["photos"][0]["version_details"].as_array().unwrap();
    assert_eq!(
        details
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        versions
    );
    let listed = agent.call("show_version", json!({"id":id})).unwrap();
    assert_eq!(listed["versions"][0]["id"], primary);

    let app = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut asked = Vec::new();
        let mut comparing = None;
        while asked.len() < 5 {
            for (to, request) in app_link::take(&path) {
                let mut problem = None;
                match &request {
                    Request::CompareVersions { id, versions, mode } => {
                        comparing = Some(VersionComparison {
                            id: *id,
                            versions: *versions,
                            mode: mode.unwrap_or(VersionComparisonMode::Overlay),
                        });
                    }
                    Request::CloseVersionComparison => comparing = None,
                    Request::State => {}
                    _ => problem = Some("Unexpected request".to_string()),
                }
                let showing = Showing {
                    open: Some(id),
                    screen: Some(Screen {
                        new_ui: true,
                        comparing_versions: comparing.clone(),
                        ..Default::default()
                    }),
                    problem,
                    ..Default::default()
                };
                app_link::answer(&to, &showing).unwrap();
                asked.push(request);
            }
            assert!(started.elapsed().as_secs() < 15);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        asked
    });
    let open = mcp_call(
        &mut agent,
        "compare_versions",
        json!({
            "action":"open", "id":id, "versions":versions
        }),
    );
    assert_eq!(open["isError"], false);
    let opened: Value = serde_json::from_str(open["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(opened["comparing_versions"]["mode"], "overlay");
    let wipe = agent
        .call(
            "compare_versions",
            json!({
                "action":"open", "id":id, "versions":versions, "mode":"wipe"
            }),
        )
        .unwrap();
    assert_eq!(wipe["comparing_versions"]["mode"], "wipe");
    let look = agent.call("show_in_app", json!({"action":"look"})).unwrap();
    assert_eq!(
        look["screen"]["comparing_versions"],
        wipe["comparing_versions"]
    );
    let closed = agent
        .call("compare_versions", json!({"action":"close"}))
        .unwrap();
    assert!(closed["comparing_versions"].is_null());
    let look = agent.call("show_in_app", json!({"action":"look"})).unwrap();
    assert!(look["screen"]["comparing_versions"].is_null());
    assert_eq!(catalog.active_develop_version(id).unwrap(), active);
    assert_eq!(
        app.join().unwrap(),
        [
            Request::CompareVersions {
                id,
                versions,
                mode: None
            },
            Request::CompareVersions {
                id,
                versions,
                mode: Some(VersionComparisonMode::Wipe)
            },
            Request::State,
            Request::CloseVersionComparison,
            Request::State,
        ]
    );
}
