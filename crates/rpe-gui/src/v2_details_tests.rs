use super::*;
use crate::smoke_helpers::fake_asset;
use crate::v2_glass::Side;
use egui_kittest::{kittest::Queryable, Harness};
use rpe_core::metadata::{GpsCoord, ImageMetadata, Orientation};

fn full() -> ImageMetadata {
    ImageMetadata {
        make: "Canon".into(),
        model: "Canon EOS R5".into(),
        lens: Some("RF24-70mm F2.8 L IS USM".into()),
        gps: Some(GpsCoord {
            latitude: 47.6062,
            longitude: -122.3321,
        }),
        artist: Some("Ada".into()),
        copyright: Some("© Ada".into()),
        ..fake_asset().metadata
    }
}

fn value(m: &ImageMetadata, name: &str) -> Option<String> {
    rows(m).into_iter().find(|r| r.0 == name).map(|r| r.1)
}

/// The real panel for a photo with this metadata.
fn panel(m: ImageMetadata, side: Side, setup: fn(&mut RpeApp)) -> Harness<'static, RpeApp> {
    let mut photo = fake_asset();
    photo.metadata = m;
    let catalog = Catalog::open_in_memory().unwrap();
    let id = catalog.insert_asset(&photo).unwrap();
    let mut app = RpeApp::new(catalog);
    app.session.select_single(id);
    app.session.enter_module(Module::Develop);
    setup(&mut app);
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| v2_library::panel(app, side, ui),
        app,
    );
    h.set_size(egui::vec2(408., 1000.));
    crate::v2::enable(&h.ctx, true);
    h.run_steps(8);
    h
}

#[test]
fn every_recorded_field_is_listed() {
    let all = rows(&full());
    let expected = [
        ("Camera", "Canon EOS R5"),
        ("Lens", "RF24-70mm F2.8 L IS USM"),
        ("Shutter", "1/250 s"),
        ("Aperture", "f/4"),
        ("ISO", "125"),
        ("Focal length", "600 mm"),
        ("Captured", "13 Jun 2026, 08:05:25"),
        ("Dimensions", "8672 × 5784 (50.2 MP)"),
        ("Orientation", "Landscape"),
        ("Artist", "Ada"),
        ("Copyright", "© Ada"),
    ];
    assert_eq!(all, expected.map(|(k, v)| (k, v.to_owned())));
    assert_eq!(
        coordinates(full().gps.unwrap()),
        "47.60620° N, 122.33210° W"
    );
}

#[test]
fn missing_iso_hides_only_iso() {
    let m = ImageMetadata {
        iso: None,
        ..full()
    };
    assert_eq!(value(&m, "ISO"), None);
    assert_eq!(value(&m, "Shutter").unwrap(), "1/250 s");
    assert_eq!(rows(&m).len(), rows(&full()).len() - 1);
}

#[test]
fn blank_and_zero_values_are_left_out() {
    let m = ImageMetadata {
        make: " ".into(),
        model: "\0".into(),
        lens: Some("  ".into()),
        iso: Some(0),
        shutter_speed: Some(0.),
        aperture: Some(f64::NAN),
        focal_length: Some(0.),
        captured_at: Some("0000-00-00T00:00:00".into()),
        width: 0,
        height: 0,
        artist: Some("\0\0".into()),
        copyright: Some(String::new()),
        ..full()
    };
    assert_eq!(rows(&m), []);
}

#[test]
fn values_read_the_way_cameras_show_them() {
    for (seconds, text) in [
        (1. / 8000., "1/8000 s"),
        (0.25, "1/4 s"),
        (0.4, "0.4 s"),
        (1., "1 s"),
        (2.5, "2.5 s"),
        (30., "30 s"),
    ] {
        let m = ImageMetadata {
            shutter_speed: Some(seconds),
            ..full()
        };
        assert_eq!(value(&m, "Shutter").unwrap(), text);
    }
    let nikon = ImageMetadata {
        make: "NIKON CORPORATION".into(),
        model: "NIKON D850".into(),
        ..full()
    };
    assert_eq!(value(&nikon, "Camera").unwrap(), "NIKON D850");
    assert_eq!(
        value(&fake_asset().metadata, "Camera").unwrap(),
        "Sony ILCE-1M2"
    );
}

#[test]
fn dimensions_follow_the_camera_crop_and_rotation() {
    let m = ImageMetadata {
        crop_area: Some([8, 8, 6000, 4000]),
        orientation: Orientation::Rotate90,
        ..full()
    };
    assert_eq!(value(&m, "Dimensions").unwrap(), "4000 × 6000 (24.0 MP)");
    assert_eq!(value(&m, "Orientation").unwrap(), "Portrait (rotated 90°)");
}

#[test]
fn impossible_positions_count_as_no_location() {
    for (latitude, longitude) in [(0., 0.), (91., 0.), (10., -181.), (f64::NAN, 5.)] {
        let gps = Some(GpsCoord {
            latitude,
            longitude,
        });
        assert!(place(&ImageMetadata { gps, ..full() }).is_none());
    }
    assert_eq!(
        map::openstreetmap_url(full().gps.unwrap()),
        "https://www.openstreetmap.org/?mlat=47.60620&mlon=-122.33210#map=13/47.60620/-122.33210"
    );
}

#[test]
fn editor_and_gallery_show_details_with_a_map() {
    let gallery = |app: &mut RpeApp| app.session.enter_module(Module::Library);
    for (side, setup) in [
        (Side::Left, (|_| {}) as fn(&mut RpeApp)),
        (Side::Right, gallery),
    ] {
        let h = panel(full(), side, setup);
        for text in ["Canon EOS R5", "1/250 s", "47.60620° N, 122.33210° W"] {
            assert!(h.query_all_by_label(text).count() > 0, "{side:?}: {text}");
        }
        h.get_by_label("Map: 47.60620° N, 122.33210° W");
        h.get_by_label("Open in OpenStreetMap");

        let h = panel(
            ImageMetadata {
                gps: None,
                ..full()
            },
            side,
            setup,
        );
        assert!(h.query_by_label_contains("Map:").is_none());
        assert!(h.query_by_label("Location").is_none());
        assert!(h.query_by_label("Open in OpenStreetMap").is_none());
    }
}

#[test]
fn rating_and_details_leave_the_current_tool_alone() {
    for tool in [DevelopToolMode::Mask, DevelopToolMode::Crop] {
        let mut h = panel(full(), Side::Left, |_| {});
        h.state_mut().set_develop_tool_mode(tool);
        v2_library::photo_action(h.state_mut(), Side::Left);
        h.run_steps(4);
        assert!(h.query_all_by_label("Canon EOS R5").count() > 0);
        h.get_by_label("4★").click();
        h.run_steps(4);
        assert_eq!(h.state().assets.iter().next().unwrap().cull.rating, 4);
        assert_eq!(h.state().tool_mode(), tool);
    }
}
