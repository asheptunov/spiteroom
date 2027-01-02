use super::*;
use egui::{epaint::Shape, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
use rpe_catalog::{Filter, NewAsset, QuerySpec};
use rpe_core::metadata::{GpsCoord, Orientation};

fn fixture(path: &std::path::Path) -> NewAsset {
    NewAsset {
        path: path.join("offline.dng"),
        filename: "offline.dng".into(),
        content_hash: "offline-fixture".into(),
        file_size: 123456,
        captured_at: Some("2026-06-13T08:05:25".into()),
        metadata: ImageMetadata {
            make: "Canon".into(),
            model: "Canon EOS R5".into(),
            lens: Some("RF28mm".into()),
            iso: Some(400),
            shutter_speed: Some(1. / 250.),
            aperture: Some(4.),
            focal_length: Some(28.),
            captured_at: Some("2026-06-13T08:05:25".into()),
            orientation: Orientation::Rotate90,
            width: 6000,
            height: 4000,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: 15360,
            black_levels: vec![512.; 4],
            wb_coeffs: [2., 1., 1.7, 1.],
            color_matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            active_area: None,
            crop_area: None,
            gps: Some(GpsCoord {
                latitude: 47.6062,
                longitude: -122.3321,
            }),
            copyright: None,
            artist: Some("Ada".into()),
        },
        develop: Default::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

struct Harness {
    context: egui::Context,
    dialog: InfoDialog,
    size: egui::Vec2,
}

impl Harness {
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        let context = self.context.clone();
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |_| {});
                self.dialog.show(&context);
            },
        )
    }

    fn text(&mut self, label: &str) -> Option<Pos2> {
        self.frame(vec![]);
        self.frame(vec![])
            .shapes
            .iter()
            .rev()
            .find_map(|shape| text_point(&shape.shape, shape.clip_rect, label))
    }

    fn click(&mut self, label: &str) {
        let _ = self.click_output(label);
    }

    fn click_output(&mut self, label: &str) -> egui::FullOutput {
        let point = self.text(label).unwrap_or_else(|| {
            let output = self.frame(vec![]);
            panic!(
                "{label} not visible at {:?}: {:?}",
                self.size,
                output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        Shape::Text(t) =>
                            Some((t.galley.text(), t.visual_bounding_rect(), shape.clip_rect)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            );
        });
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(point), event(true)]);
        let output = self.frame(vec![event(false)]);
        self.frame(vec![]);
        output
    }
}

fn text_point(shape: &Shape, clip: Rect, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.text() == label => {
            let point = text.visual_bounding_rect().center();
            clip.contains(point).then_some(point)
        }
        Shape::Vec(shapes) => shapes
            .iter()
            .find_map(|shape| text_point(shape, clip, label)),
        _ => None,
    }
}

#[test]
fn info_reads_offline_catalog_details_and_saves_metadata_independently() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.rpedb");
    let catalog = Rc::new(Catalog::open(&db).unwrap());
    let original = fixture(dir.path());
    let id = catalog.insert_asset(&original).unwrap();
    let asset = catalog.get(id).unwrap().unwrap();
    assert!(!asset.path.exists());
    let mut info = InfoDialog::new(Rc::clone(&catalog), &asset, asset.filename.clone());
    info.open();
    let context = egui::Context::default();
    super::super::tablet::style(&context);
    let mut h = Harness {
        context,
        dialog: info,
        size: egui::vec2(820., 1024.),
    };
    for text in [
        "123.5 KB",
        "Canon EOS R5",
        "1/250 s",
        "4000 × 6000 (24.0 MP)",
        "47.60620° N, 122.33210° W",
    ] {
        if h.text(text).is_none() {
            let output = h.frame(vec![]);
            panic!(
                "missing {text}: {:?}",
                output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        Shape::Text(t) =>
                            Some((t.galley.text(), t.visual_bounding_rect(), shape.clip_rect)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            );
        }
    }
    assert!(h
        .context
        .data(|data| data.get_temp::<egui::TextureHandle>(egui::Id::new("location map")))
        .is_some());
    // A host context records the native integration command without opening
    // a browser or sending the synthetic coordinates anywhere.
    assert!(!h
        .frame(vec![])
        .platform_output
        .commands
        .iter()
        .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_))));
    let output = h.click_output("Open in OpenStreetMap");
    assert!(output.platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::OpenUrl(url) if url.url == "https://www.openstreetmap.org/?mlat=47.60620&mlon=-122.33210#map=13/47.60620/-122.33210")));
    assert!(!h
        .frame(vec![])
        .platform_output
        .commands
        .iter()
        .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_))));
    h.click("Rating & tags");
    h.click("4★");
    h.click("Pick");
    h.click("No label");
    h.click("Purple");
    h.click("Tag name");
    h.frame(vec![Event::Text("Travel".into())]);
    h.click("Add");
    h.click("Close");
    assert!(!h.dialog.is_open());
    drop(h);
    drop(catalog);
    let reopened = Catalog::open(&db).unwrap();
    let asset = reopened.get(id).unwrap().unwrap();
    assert_eq!(
        (asset.cull.rating, asset.cull.flag, asset.cull.label),
        (4, Flag::Pick, ColorLabel::Purple)
    );
    assert_eq!(asset.cull.tags, ["Travel"]);
    assert_eq!(asset.metadata, original.metadata);
    assert_eq!(
        reopened
            .query_photo_summaries(&QuerySpec {
                filter: Filter {
                    min_rating: Some(4),
                    flag: Some(Flag::Pick),
                    label: Some(ColorLabel::Purple),
                    tag: Some("travel".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap()[0]
            .id,
        id
    );
}

#[test]
fn compact_info_organize_controls_and_clear_are_reachable() {
    let catalog = Rc::new(Catalog::open_in_memory().unwrap());
    let original = fixture(std::path::Path::new("/offline-fixture"));
    let id = catalog.insert_asset(&original).unwrap();
    let asset = catalog.get(id).unwrap().unwrap();
    let mut info = InfoDialog::new(Rc::clone(&catalog), &asset, asset.filename.clone());
    info.open();
    let context = egui::Context::default();
    super::super::tablet::style(&context);
    let mut h = Harness {
        context,
        dialog: info,
        size: egui::vec2(390., 760.),
    };
    h.click("Rating & tags");
    h.click("5★");
    h.click("Reject");
    h.click("Clear");
    h.click("None");
    h.click("Close");
    let cull = catalog.get(id).unwrap().unwrap().cull;
    assert_eq!(cull.rating, 0);
    assert_eq!(cull.flag, Flag::Unflagged);
}
