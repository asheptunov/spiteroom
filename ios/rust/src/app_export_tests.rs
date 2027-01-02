use super::*;
use crate::app::Shown;
use rpe_core::{Crop, Orientation};

#[test]
fn export_size_follows_current_crop_and_orientation_even_with_a_stale_preview() {
    let mut app = PreviewApp::from_path("photo.ARW".into());
    app.shown = Some(Shown {
        id: 0,
        interactive: false,
        crop: None,
        oriented_size: (4000, 6000),
        orientation: Some(Orientation::Rotate90),
    });
    app.edits.working_mut().orientation = Some(Orientation::Rotate180);
    app.edits.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.6,
        angle: 4.0,
    });
    assert_eq!(app.export_dimensions(), Some((3000, 2400)));
}
