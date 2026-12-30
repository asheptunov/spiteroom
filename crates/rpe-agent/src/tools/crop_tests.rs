use super::*;
use crate::{testing, tools::Agent};
use rpe_catalog::{agent_sharing, NewAsset};
use rpe_core::Orientation;

#[test]
fn planned_crop_previews_and_undo_on_rotated_cropped_photo() {
    let dir = tempfile::tempdir().unwrap();
    let (path, catalog) = testing::catalog(dir.path());
    let file = dir.path().join("landscape.dng");
    let samples: Vec<u16> = (0..64 * 32).map(|n| 4000 + n * 12).collect();
    std::fs::write(&file, rpe_core::test_support::mosaic_dng(64, 32, &samples)).unwrap();
    let before = DevelopSettings {
        orientation: Some(Orientation::Rotate90),
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.8,
            height: 0.6,
            angle: -1.0,
        }),
        ..Default::default()
    };
    let id = catalog
        .insert_asset(&NewAsset {
            metadata: rpe_core::probe(&file).unwrap(),
            path: file,
            filename: "landscape.dng".into(),
            content_hash: "landscape".into(),
            file_size: 1,
            captured_at: None,
            develop: before.clone(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    agent_sharing::save(&path, agent_sharing::Sharing { previews: true }).unwrap();
    let mut agent = Agent::open(&path).unwrap();
    let current = || catalog.get(id).unwrap().unwrap().develop;
    let original = agent.call("view_photos", json!({"ids":[id]})).unwrap();
    let plan = agent
        .call(
            "plan_edits",
            json!({"edits":[{
                "ids":[id],"name":"Square","version":"current","crop":{"aspect":"1:1","angle":12}
            }]}),
        )
        .unwrap();
    let crop: Crop = serde_json::from_value(plan["edits"]["shown"][0]["crop"].clone()).unwrap();
    assert_eq!(crop.angle, 12.0);
    assert!((crop.width - 0.8).abs() < 1e-5);
    assert!((crop.height - 0.4).abs() < 1e-5);
    assert!(fits_rotated(&crop, 0.5));
    let preview = agent
        .call("view_photos", json!({"ids":[id],"plan_id":plan["plan_id"]}))
        .unwrap();
    let proposed = &preview["photos"][0]["jpeg"];
    assert!(proposed.is_string(), "{preview}");
    assert_ne!(proposed, &original["photos"][0]["jpeg"]);
    assert_eq!(current(), before);
    agent
        .call("apply_plan", json!({"plan_id":plan["plan_id"]}))
        .unwrap();
    assert_eq!(current().crop, Some(crop));
    let saved = agent.call("view_photos", json!({"ids":[id]})).unwrap();
    assert_eq!(&saved["photos"][0]["jpeg"], proposed);
    agent.call("undo_batch", json!({})).unwrap();
    assert_eq!(current(), before);
}

#[test]
fn direct_crop_fits_corners_and_anchors_new_masks() {
    let dir = tempfile::tempdir().unwrap();
    let (path, catalog) = testing::catalog(dir.path());
    let id = testing::add(&catalog, "raw.dng", "2026-01-01T14:00:00");
    let mut agent = Agent::open(&path).unwrap();
    let edit = agent.call("edit_photos",json!({
        "ids":[id], "crop":{"angle":45,"aspect":"4:5"},
        "masks":[{"name":"Sky","linear":{"from":[0,0],"to":[0,1]},"sliders":{"exposure":-1}}]
    })).unwrap();
    let settings = agent.photo(id).unwrap().develop;
    let crop = settings.crop.unwrap();
    assert_eq!(edit["edits"][0]["crop"], json!(crop));
    assert!(fits_rotated(&crop, 1.5));
    assert!(crop.height < 1.0);
    assert!((1.5 * crop.width / crop.height - 0.8).abs() < 1e-5);
    assert_eq!(settings.masks[0].components[0].anchor, Some(crop));
    agent
        .call("edit_photos", json!({"ids":[id],"crop":{"reset":true}}))
        .unwrap();
    let reset = agent.photo(id).unwrap().develop;
    assert_eq!(reset.crop, None);
    assert_eq!(reset.masks, settings.masks);
}

#[test]
fn crop_rect_uses_full_frame_and_rejects_invalid_edits() {
    let mut asset = testing::asset(1, "raw.dng", "2026-01-01T14:00:00");
    asset.metadata.orientation = Orientation::Rotate90;
    asset.metadata.crop_area = Some([0, 0, 5000, 4000]);
    let mut out = asset.develop;
    out.crop = Some(Crop {
        width: 0.5,
        height: 0.5,
        ..Default::default()
    });
    let mut apply = |crop: Value| {
        serde_json::from_value::<CropEdit>(crop)
            .unwrap()
            .apply(&asset.metadata, &mut out)
    };
    for bad in [
        json!({}),
        json!({"angle":-46}),
        json!({"aspect":"3:0"}),
        json!({"rect":{"x":0.2,"y":0.0,"width":0.9,"height":1}}),
        json!({"rect":{"x":0.2,"y":0.0,"width":0.04,"height":1}}),
    ] {
        assert!(apply(bad).is_err());
    }
    apply(json!({"rect":{"x":0.5,"y":0.0,"width":0.5,"height":1},"aspect":"1:1"})).unwrap();
    let crop = out.crop.unwrap();
    assert_eq!(crop.x, 0.5);
    assert!((crop.height - 0.4).abs() < 1e-5);
}
