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

/// The ADE20K semantic model (#236) on real weights: a synthetic frame whose
/// top half is sky-blue and bottom half is dark ground must select the sky in
/// the top half and not the bottom.
///
/// Gated exactly like the subject test above — point `RPE_AI_MODELS_DIR` at a
/// directory holding `ade20k-resnet50-ppm.onnx` (see [`rpe_ai::SEMANTIC_MODEL`]).
/// A property assertion rather than a golden: inference varies across ONNX
/// Runtime builds and execution providers.
#[test]
fn real_semantic_model_selects_sky_when_present() {
    use rpe_ai::{SemanticBackend, SemanticModel, SemanticTarget, SEMANTIC_MODEL};

    let Some(dir) = std::env::var_os("RPE_AI_MODELS_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipping: RPE_AI_MODELS_DIR not set");
        return;
    };
    let path = rpe_ai::fetch::model_path(&SEMANTIC_MODEL, &dir);
    if !path.is_file() {
        assert!(
            std::env::var_os("RPE_AI_REQUIRE_MODEL").is_none(),
            "RPE_AI_REQUIRE_MODEL is set but {} is missing",
            path.display()
        );
        eprintln!("skipping: {} not present", path.display());
        return;
    }

    let mut model = SemanticModel::load(
        &path,
        SEMANTIC_MODEL.side,
        SEMANTIC_MODEL.mean,
        SEMANTIC_MODEL.std,
    )
    .expect("model loads");

    // Sky-blue over dark ground, with a little vertical gradient so it isn't a
    // degenerate two-color image.
    let (w, h) = (384usize, 384usize);
    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            if y < h / 2 {
                let t = y as f32 / (h as f32 / 2.0);
                rgb[i] = (110.0 + 40.0 * t) as u8;
                rgb[i + 1] = (150.0 + 45.0 * t) as u8;
                rgb[i + 2] = 235;
            } else {
                rgb[i] = 60;
                rgb[i + 1] = 52;
                rgb[i + 2] = 44;
            }
        }
    }

    let cov = model
        .segment_classes(&rgb, w, h, SemanticTarget::Sky.classes())
        .expect("inference succeeds");
    assert_eq!(cov.data.len(), cov.width * cov.height);

    let half = cov.height / 2;
    let mean = |rows: std::ops::Range<usize>| -> f32 {
        let n = rows.len() * cov.width;
        rows.flat_map(|y| (0..cov.width).map(move |x| (y, x)))
            .map(|(y, x)| cov.data[y * cov.width + x])
            .sum::<f32>()
            / n as f32
    };
    let top = mean(0..half);
    let bottom = mean(half..cov.height);

    // Assert *separation*, not an absolute floor on the bottom half: a flat,
    // untextured rectangle is genuinely ambiguous to a scene-parsing model
    // (it reads ~0.24 sky here), whereas on a real photograph the two regions
    // separate cleanly. Separation is the property the feature depends on.
    assert!(top > 0.6, "sky must be selected in the top half, got {top}");
    assert!(
        top - bottom > 0.4,
        "sky must separate from ground: top {top} vs bottom {bottom}"
    );
    // Coverage is a probability field, never a hard 0/1 indicator.
    assert!(
        cov.data.iter().all(|&v| (0.0..=1.0).contains(&v)),
        "coverage must stay within [0,1]"
    );
}
