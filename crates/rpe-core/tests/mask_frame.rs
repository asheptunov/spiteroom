//! #561: an AI mask records the burst frame it was selected from, without
//! changing how other masks are saved.
use rpe_core::{MaskGeometry, RasterSource};

fn sky() -> MaskGeometry {
    MaskGeometry::raster_from_coverage_with_source(2, 1, &[1., 0.], Some(RasterSource::Sky))
}

fn frame(geometry: &MaskGeometry) -> Option<u32> {
    match geometry {
        MaskGeometry::Raster { frame, .. } => *frame,
        _ => None,
    }
}

#[test]
fn an_unrecorded_frame_is_saved_as_before() {
    let json = serde_json::to_string(&sky()).unwrap();
    assert!(!json.contains("frame"), "{json}");
    let loaded: MaskGeometry = serde_json::from_str(&json).unwrap();
    assert_eq!(frame(&loaded), None);
}

#[test]
fn a_recorded_frame_round_trips() {
    for made_from in [0, 7] {
        let mask = sky().with_frame(made_from);
        let json = serde_json::to_string(&mask).unwrap();
        let loaded: MaskGeometry = serde_json::from_str(&json).unwrap();
        assert_eq!(frame(&loaded), Some(made_from));
        assert_eq!(loaded, mask);
    }
}

#[test]
fn shapes_have_no_frame() {
    let shape = MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 1.],
    };
    assert_eq!(shape.clone().with_frame(3), shape);
}
