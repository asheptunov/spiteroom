use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use rpe_core::{
    export::{encode, ExportFormat},
    render::RenderParams,
    Renderer,
};

fn request(agent: &mut Agent, tool: &str, args: Value) -> Result<Value> {
    let ask = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{"name":tool,"arguments":args}});
    let mut output = Vec::new();
    crate::mcp::serve(agent, ask.to_string().as_bytes(), &mut output)?;
    let answer: Value = serde_json::from_slice(&output)?;
    let result = &answer["result"];
    if result["isError"] == true {
        return Err(anyhow!("{}", result["content"][0]["text"]));
    }
    Ok(result.clone())
}

fn facts(result: Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn picture(agent: &mut Agent, id: i64, plan: Option<&str>) -> Vec<u8> {
    let mut args = json!({"ids":[id]});
    if let Some(plan) = plan {
        args["plan_id"] = json!(plan);
    }
    let answer = request(agent, "view_photos", args).unwrap();
    STANDARD
        .decode(answer["content"][2]["data"].as_str().unwrap())
        .unwrap()
}

#[test]
fn camera_looks_through_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let (db, catalog) = crate::testing::catalog(dir.path());
    let raw_path = dir.path().join("photo.dng");
    let profile_path = dir.path().join("source.dcp");
    let (raw, profile) = rpe_core::test_support::dcp_pair();
    std::fs::write(&raw_path, raw).unwrap();
    std::fs::write(&profile_path, profile).unwrap();
    let id = crate::testing::add_file(&catalog, &raw_path);
    let mut initial = catalog.get(id).unwrap().unwrap().develop;
    initial.upgrade_process();
    let mut selected = initial.clone();
    let input = probe_dcp_input(&raw_path, 0).unwrap();
    let profile = ProfileStore::for_catalog(&db)
        .bind(&mut selected, &input, &profile_path)
        .unwrap();
    let look = format!("dcp:{profile}");
    const SYNTH_LOOK: &str = concat!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
        r#"<r:Description xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/" r:about="" "#,
        r#"c:PresetType="Look" c:UUID="0123456789abcdef0123456789abcdef" "#,
        r#"c:CameraProfile="Adobe Standard" c:SupportsAmount="False" c:SupportsColor="True" "#,
        r#"c:SupportsMonochrome="False" c:SupportsNormalDynamicRange="True" "#,
        r#"c:SupportsSceneReferred="True" c:SupportsOutputReferred="False" c:HasSettings="True" "#,
        r#"c:LookTable="ACCD0147DEBEDA3BD685F6F8A552ABB8" "#,
        r#"c:Table_ACCD0147DEBEDA3BD685F6F8A552ABB8="z1000KZk$uBRLy1efW)3=X0ezsWAg4hUF71D9e[5P1">"#,
        r#"<c:Name><r:Alt><r:li xml:lang="x-default">Synthetic Look</r:li></r:Alt></c:Name>"#,
        r#"<c:ToneCurvePV2012><r:Seq><r:li>0, 0</r:li><r:li>128, 118</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012>"#,
        r#"</r:Description></r:RDF></x:xmpmeta>"#,
    );
    let source = dir.path().join("look.xmp");
    std::fs::write(&source, SYNTH_LOOK).unwrap();
    let mut with_creative = selected.clone();
    let creative = LookStore::for_catalog(&db)
        .bind(&mut with_creative, &source)
        .unwrap();
    let creative = format!("xmp:{creative}");
    rpe_catalog::agent_sharing::save(&db, rpe_catalog::agent_sharing::Sharing { previews: true })
        .unwrap();
    let mut agent = Agent::open(&db).unwrap();
    let listed =
        |agent: &mut Agent| facts(request(agent, "list_camera_looks", json!({"id":id})).unwrap());
    let find = |list: Value| {
        list["looks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["look"] == look)
            .unwrap()
            .clone()
    };
    let before = find(listed(&mut agent));
    assert_eq!(before["available"], false);
    assert!(before["reason"].as_str().unwrap().contains("V2"));
    assert!(request(
        &mut agent,
        "apply_camera_look",
        json!({"id":id,"look":look})
    )
    .is_err());
    catalog.update_develop(id, &initial).unwrap();
    assert_eq!(find(listed(&mut agent))["available"], true);
    // Check the actual DNG's camera model rather than the catalog's metadata.
    let other_path = dir.path().join("other.dng");
    let (mut other, _) = rpe_core::test_support::dcp_pair();
    let model = other
        .windows(b"Test Camera".len())
        .position(|w| w == b"Test Camera")
        .unwrap();
    other[model..model + b"Test Camera".len()].copy_from_slice(b"Other Model");
    std::fs::write(&other_path, other).unwrap();
    let other = crate::testing::add_file(&catalog, &other_path);
    catalog.update_develop(other, &initial).unwrap();
    let incompatible = find(facts(
        request(&mut agent, "list_camera_looks", json!({"id":other})).unwrap(),
    ));
    assert_eq!(incompatible["available"], false);
    assert!(incompatible["reason"]
        .as_str()
        .unwrap()
        .contains("for this camera"));
    assert!(request(
        &mut agent,
        "apply_camera_look",
        json!({"id":other,"look":look})
    )
    .is_err());
    assert!(request(
        &mut agent,
        "apply_camera_look",
        json!({"id":id,"look":creative})
    )
    .unwrap_err()
    .to_string()
    .contains("local camera profile"));
    let args = json!({"id":id,"look":look,"version":"current","plan":true});
    let plan = facts(request(&mut agent, "apply_camera_look", args.clone()).unwrap());
    let plan_id = plan["plan_id"].as_str().unwrap();
    let baseline = picture(&mut agent, id, None);
    let proposed = picture(&mut agent, id, Some(plan_id));
    assert_ne!(proposed, baseline);
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, initial);
    let result = facts(request(&mut agent, "apply_plan", json!({"plan_id":plan_id})).unwrap());
    assert_eq!(result["changed"], 1);
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, selected);
    assert_eq!(picture(&mut agent, id, None), proposed);
    // The app's export uses this same catalog resolver and full-size renderer.
    let decoded = rpe_core::raw::decode_editable(&raw_path, 0).unwrap();
    let image = rpe_catalog::dcp::renderer_for(Some(&db), &decoded, &raw_path, &selected)
        .unwrap()
        .render(&decoded, &selected, &RenderParams::full())
        .unwrap()
        .image;
    let export = encode(&image, ExportFormat::Jpeg { quality: 80 }).unwrap();
    assert_eq!(export, proposed);
    let overlay = facts(
        request(
            &mut agent,
            "apply_camera_look",
            json!({"id":id,"look":creative,"version":"current"}),
        )
        .unwrap(),
    );
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, with_creative);
    assert_ne!(picture(&mut agent, id, None), proposed);
    request(&mut agent, "undo_batch", json!({"batch":overlay["batch"]})).unwrap();
    assert_eq!(picture(&mut agent, id, None), proposed);
    request(&mut agent, "undo_batch", json!({"batch":result["batch"]})).unwrap();
    assert_eq!(picture(&mut agent, id, None), baseline);
    let plan = facts(request(&mut agent, "apply_camera_look", args.clone()).unwrap());
    let built_in = facts(
        request(
            &mut agent,
            "apply_camera_look",
            json!({"id":id,"look":"monochrome","version":"current"}),
        )
        .unwrap(),
    );
    assert_eq!(
        catalog.get(id).unwrap().unwrap().develop.profile,
        Profile::Monochrome
    );
    let stale =
        facts(request(&mut agent, "apply_plan", json!({"plan_id":plan["plan_id"]})).unwrap());
    assert_eq!(stale["changed"], 0);
    assert!(stale["skipped"].to_string().contains("changed since"));
    request(&mut agent, "undo_batch", json!({"batch":built_in["batch"]})).unwrap();
    let plan = facts(request(&mut agent, "apply_camera_look", args).unwrap());
    std::fs::remove_file(
        dir.path()
            .join("dcp-profiles")
            .join(format!("{profile}.dcp")),
    )
    .unwrap();
    let result =
        facts(request(&mut agent, "apply_plan", json!({"plan_id":plan["plan_id"]})).unwrap());
    assert_eq!(result["changed"], 0);
    assert!(result["skipped"].to_string().contains("missing"));
}
