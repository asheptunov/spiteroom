use super::*;
use crate::tools::{
    tests::{one_real_photo, request},
    Agent,
};
use rpe_ai::{AiError, Coverage};
use rpe_core::{CombineOp, Crop};
use serde_json::{json, Value};

struct LeftHalf;

impl SubjectBackend for LeftHalf {
    fn segment(&mut self, rgb: &[u8], w: usize, h: usize) -> Result<Coverage, AiError> {
        assert_eq!(rgb.len(), w * h * 3);
        assert!(w > 0 && h > 0);
        assert!(rgb.iter().any(|&v| v != 0));
        Ok(Coverage {
            width: 2,
            height: 1,
            data: vec![1.0, 0.0],
        })
    }
}

fn call(agent: &mut Agent, tool: &str, args: Value) -> Value {
    let reply = request(agent, tool, args);
    assert_eq!(reply["isError"], false, "{reply}");
    serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn preview_refine_and_undo_subject_and_brush_masks() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let crop = Crop {
        x: 0.1,
        width: 0.8,
        ..Crop::default()
    };
    let mut before = agent.catalog.get(id).unwrap().unwrap().develop;
    before.crop = Some(crop);
    agent.catalog.update_develop(id, &before).unwrap();
    agent.subject_loader = || Ok(Box::new(LeftHalf));
    let photo = json!({"ids":[id]});
    let original = request(&mut agent, "view_photos", photo.clone());
    let edit = json!({"ids":[id], "version":"current", "masks":[
        {"name":"Bird","subject":true,"sliders":{"exposure":-2}},
        {"name":"Light","brush":{"points":[[0.8,0.4],[0.8,0.6]],"radius":0.1,"flow":100},"sliders":{"exposure":1}}
    ]});
    let plan = call(&mut agent, "plan_edits", json!({"edits":[edit]}));
    agent.subject_loader = || panic!("a baked mask must not need the model again");
    let preview = request(
        &mut agent,
        "view_photos",
        json!({"ids":[id],"plan_id":plan["plan_id"]}),
    );
    let data = &preview["content"][2]["data"];
    assert!(data.is_string(), "{preview}");
    assert_ne!(data, &original["content"][2]["data"]);
    assert_eq!(agent.catalog.get(id).unwrap().unwrap().develop, before);
    call(&mut agent, "apply_plan", json!({"plan_id":plan["plan_id"]}));
    let saved = request(&mut agent, "view_photos", photo.clone());
    assert_eq!(data, &saved["content"][2]["data"]);
    let applied = agent.catalog.get(id).unwrap().unwrap().develop;
    assert_eq!(applied.masks.len(), 2);
    assert!(applied
        .masks
        .iter()
        .all(|m| m.components[0].anchor == Some(crop)));
    assert!(matches!(
        applied.masks[0].components[0].geometry,
        MaskGeometry::Raster {
            source: Some(RasterSource::Subject),
            frame: Some(0),
            ..
        }
    ));
    let refine = json!({"ids":[id],"masks":[
        {"name":"bird","combine":"subtract","brush":{"points":[[0.2,0.5]],"radius":0.15,"flow":100}},
        {"name":"Light","combine":"add","brush":{"points":[[0.9,0.5]],"radius":0.03,"auto_mask":true}}
    ]});
    call(&mut agent, "edit_photos", refine);
    let refined = agent.catalog.get(id).unwrap().unwrap().develop;
    assert_eq!(refined.masks[0].components[1].op, CombineOp::Subtract);
    assert_eq!(refined.masks[1].components[1].op, CombineOp::Add);
    let shown = call(&mut agent, "inspect_photos", photo.clone());
    let masks = &shown["photos"][0]["masks"];
    assert_eq!(masks[0]["name"], "Bird");
    assert_eq!(masks[0]["shapes"][0]["subject"], true);
    assert_eq!(masks[0]["shapes"][1]["combine"], "subtract");
    assert_eq!(masks[1]["shapes"][0]["brush"]["points"], 2);
    let changed = request(&mut agent, "view_photos", photo);
    assert!(changed["content"][2]["data"].is_string());
    assert_ne!(data, &changed["content"][2]["data"]);
    call(&mut agent, "undo_batch", json!({}));
    assert_eq!(agent.catalog.get(id).unwrap().unwrap().develop, applied);
}

#[test]
fn unavailable_model_leaves_the_photo_and_model_directory_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    agent.subject_loader = || {
        let empty = tempfile::tempdir().unwrap();
        let result = load(empty.path());
        assert_eq!(empty.path().read_dir().unwrap().count(), 0);
        result
    };
    let args = json!({"ids":[id], "masks":[
        {"name":"Dab","brush":{"points":[[0,0]],"radius":0.1}},
        {"name":"Bird","subject":true}
    ]});
    let reply = request(&mut agent, "edit_photos", args);
    assert_eq!(reply["isError"], true);
    assert!(reply["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("approve the model download"));
    assert!(agent
        .catalog
        .get(id)
        .unwrap()
        .unwrap()
        .develop
        .masks
        .is_empty());
}

#[test]
fn preview_and_undo_a_crop_with_masks_over_a_camera_look() {
    let dir = tempfile::tempdir().unwrap();
    let (mut agent, id) = one_real_photo(dir.path());
    let original = agent.photo(id).unwrap().develop;
    let choices = call(&mut agent, "list_camera_looks", json!({"id":id}));
    assert!(choices["looks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["look"] == "monochrome" && row["available"] == true));
    call(
        &mut agent,
        "apply_camera_look",
        json!({"id":id,"look":"monochrome","version":"current"}),
    );
    let monochrome = agent.photo(id).unwrap().develop;
    assert_eq!(monochrome.profile, rpe_core::Profile::Monochrome);
    agent.subject_loader = || Ok(Box::new(LeftHalf));
    let plan = call(
        &mut agent,
        "plan_edits",
        json!({"edits":[{
            "ids":[id],"version":"current","crop":{"aspect":"1:1","angle":2},
            "masks":[{"name":"Subject","subject":true,"sliders":{"exposure":0.5}},
                {"name":"Subject","combine":"subtract","brush":{"points":[[0.1,0.2]],"radius":0.1}}]
        }]}),
    );
    let preview = request(
        &mut agent,
        "view_photos",
        json!({"ids":[id],"plan_id":plan["plan_id"]}),
    );
    assert!(preview["content"][2]["data"].is_string(), "{preview}");
    assert_eq!(agent.photo(id).unwrap().develop, monochrome);
    call(&mut agent, "apply_plan", json!({"plan_id":plan["plan_id"]}));
    let applied = agent.photo(id).unwrap().develop;
    assert_eq!(applied.profile, monochrome.profile);
    assert_eq!(applied.crop.unwrap().angle, 2.);
    assert_eq!(applied.masks[0].components.len(), 2);
    assert!(applied.masks[0]
        .components
        .iter()
        .all(|c| c.anchor == applied.crop));
    let rendered = request(&mut agent, "view_photos", json!({"ids":[id]}));
    assert_eq!(
        preview["content"][2]["data"],
        rendered["content"][2]["data"]
    );
    call(&mut agent, "undo_batch", json!({}));
    assert_eq!(agent.photo(id).unwrap().develop, monochrome);
    call(&mut agent, "undo_batch", json!({}));
    assert_eq!(agent.photo(id).unwrap().develop, original);
}
