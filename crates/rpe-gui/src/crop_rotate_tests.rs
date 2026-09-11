use super::*;

#[test]
fn ruler_correction_levels_to_the_nearest_axis() {
    // Nearly horizontal, sloping down-right on screen → the image must
    // turn counter-clockwise (negative) to level it.
    let c = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(100.0, 10.0)).unwrap();
    assert!((c - (-5.71)).abs() < 0.05);
    // Nearly vertical, leaning right → clockwise (positive) to plumb.
    let c = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(10.0, 100.0)).unwrap();
    assert!((c - 5.71).abs() < 0.05);
    // Only the line matters, not the stroke direction.
    let a = ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(100.0, 10.0)).unwrap();
    let b = ruler_correction(egui::pos2(100.0, 10.0), egui::pos2(0.0, 0.0)).unwrap();
    assert!((a - b).abs() < 1e-4);
    // Too short to read a direction from.
    assert!(ruler_correction(egui::pos2(0.0, 0.0), egui::pos2(3.0, 2.0)).is_none());
}

#[test]
fn angle_delta_takes_the_short_way_around() {
    assert!((angle_delta(10.0, 30.0) - 20.0).abs() < 1e-4);
    assert!((angle_delta(30.0, 10.0) + 20.0).abs() < 1e-4);
    // Across the ±180 seam.
    assert!((angle_delta(170.0, -170.0) - 20.0).abs() < 1e-4);
    assert!((angle_delta(-170.0, 170.0) + 20.0).abs() < 1e-4);
}

#[test]
fn pointer_angle_is_clockwise_positive() {
    let c = egui::pos2(0.0, 0.0);
    assert!(
        pointer_angle(c, egui::pos2(10.0, 0.0)).abs() < 1e-4,
        "right is 0"
    );
    // Screen y grows downward, so below the center is +90°.
    assert!((pointer_angle(c, egui::pos2(0.0, 10.0)) - 90.0).abs() < 1e-4);
    assert!((pointer_angle(c, egui::pos2(0.0, -10.0)) + 90.0).abs() < 1e-4);
}
