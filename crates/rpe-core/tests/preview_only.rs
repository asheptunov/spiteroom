//! Files that open but can't be developed yet: small RAW and linear DNG (#593).

use rpe_core::raw::decode_editable;
use rpe_core::{decode, embedded_preview, render_preview, test_support, CoreError};

#[test]
fn several_values_per_pixel_are_refused_and_a_mosaic_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let linear = dir.path().join("linear.dng");
    std::fs::write(&linear, test_support::linear_dng()).unwrap();
    let raw = decode(&linear).expect("still opens, so it can be imported");
    assert_eq!(raw.metadata.cpp, 3);
    assert!(matches!(
        decode_editable(&linear, 0),
        Err(CoreError::PreviewOnly)
    ));
    assert!(matches!(
        render_preview(&linear, 64),
        Err(CoreError::PreviewOnly)
    ));

    let mosaic = dir.path().join("mosaic.dng");
    std::fs::write(&mosaic, test_support::dcp_pair().0).unwrap();
    assert!(decode_editable(&mosaic, 0).is_ok());
    // A missing file keeps its own reason.
    assert!(matches!(
        decode_editable(&dir.path().join("gone.dng"), 0),
        Err(CoreError::NotFound(_))
    ));
}

#[test]
fn a_real_small_raw_is_refused_but_has_a_preview() {
    let Some(files) = test_support::fixtures_or_skip(&["nikon_d810_sraw.NEF"]) else {
        return;
    };
    assert!(matches!(
        decode_editable(&files[0], 0),
        Err(CoreError::PreviewOnly)
    ));
    let preview = embedded_preview(&files[0]).unwrap().expect("camera JPEG");
    assert!(preview.width > 1000);
}
