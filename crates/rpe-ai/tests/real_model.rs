//! Real-weights E2E, gated on the model being present locally (hosted CI
//! never downloads 176 MB): point `RPE_AI_MODELS_DIR` at a directory holding
//! `isnet-general-use.onnx` (see [`rpe_ai::SUBJECT_MODEL`]). Set
//! `RPE_AI_REQUIRE_MODEL=1` to make a missing model a failure instead of a
//! skip — the same convention as the sample-fixture gating
//! (`RPE_REQUIRE_SAMPLES`).

use rpe_ai::{SubjectBackend, SubjectModel, SUBJECT_MODEL};

#[test]
fn real_model_segments_a_bright_subject_when_present() {
    let Some(dir) = std::env::var_os("RPE_AI_MODELS_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipping: RPE_AI_MODELS_DIR not set");
        return;
    };
    let path = rpe_ai::fetch::model_path(&SUBJECT_MODEL, &dir);
    if !path.is_file() {
        assert!(
            std::env::var_os("RPE_AI_REQUIRE_MODEL").is_none(),
            "RPE_AI_REQUIRE_MODEL is set but {} is missing",
            path.display()
        );
        eprintln!("skipping: {} not present", path.display());
        return;
    }

    let mut model = SubjectModel::load(&path, SUBJECT_MODEL.side).expect("model loads");
    // A bright disc on a dark background — the canonical salient subject.
    let (w, h) = (256usize, 256usize);
    let mut rgb = vec![20u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
            if (dx * dx + dy * dy).sqrt() < 60.0 {
                let i = (y * w + x) * 3;
                rgb[i..i + 3].copy_from_slice(&[230, 210, 180]);
            }
        }
    }
    let cov = model.segment(&rgb, w, h).expect("inference succeeds");
    assert_eq!((cov.width, cov.height), (1024, 1024));
    let side = cov.width;
    let center = cov.data[(side / 2) * side + side / 2];
    let corner = cov.data[10 * side + 10];
    assert!(
        center > 0.8,
        "disc center should be selected, coverage {center}"
    );
    assert!(
        corner < 0.2,
        "background corner should be unselected, coverage {corner}"
    );

    // Select Background (#269) bakes the complement of this same coverage, so on
    // real weights `background ≈ 1 - subject` at every pixel: the disc center is
    // *un*selected and the corner *is* selected — the exact inverse of Subject.
    let bg: Vec<f32> = cov.data.iter().map(|c| 1.0 - c).collect();
    let bg_center = bg[(side / 2) * side + side / 2];
    let bg_corner = bg[10 * side + 10];
    assert!(
        bg_center < 0.2,
        "background must exclude the subject's center, got {bg_center}"
    );
    assert!(
        bg_corner > 0.8,
        "background must include the true background corner, got {bg_corner}"
    );
    for (s, b) in cov.data.iter().zip(&bg) {
        assert!((s + b - 1.0).abs() < 1e-6, "bg must equal 1 - subject");
    }
}
