//! Real pinned weights: set RPE_DENOISE_MODELS_DIR and RPE_DENOISE_REQUIRE_MODEL=1.
use rpe_ai::{
    denoise::{Backend, Model, SIDE},
    denoise_store,
};
#[test]
fn real_color_model_reduces_noise_without_changing_flat_field_color() {
    println!("ONNX Runtime: {}", ort::info());
    let Some(dir) = std::env::var_os("RPE_DENOISE_MODELS_DIR") else {
        assert!(
            std::env::var_os("RPE_DENOISE_REQUIRE_MODEL").is_none(),
            "real model path required"
        );
        return;
    };
    let path = denoise_store::verified(std::path::Path::new(&dir)).expect("pinned model verifies");
    let cpu = std::env::var_os("RPE_DENOISE_CPU_ONLY").is_some();
    let mut model = Model::load(&path, cpu).expect("real denoiser loads");
    let n = SIDE * SIDE;
    let mut seed = 123u32;
    let input: Vec<f32> = (0..3 * n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            0.4 + (seed as f32 / u32::MAX as f32 - 0.5) * 0.08
        })
        .collect();
    let started = std::time::Instant::now();
    let output = model.infer(input.clone()).expect("real inference succeeds");
    let error = |p: &[f32]| p.iter().map(|v| (v - 0.4).powi(2)).sum::<f32>() / p.len() as f32;
    eprintln!(
        "provider={} tile_seconds={} input_mse={} output_mse={}",
        model.provider,
        started.elapsed().as_secs_f64(),
        error(&input),
        error(&output)
    );
    assert!(
        error(&output) < error(&input) * 0.5,
        "denoiser must reduce synthetic color noise"
    );
    for channel in output.chunks(n) {
        let mean = channel.iter().sum::<f32>() / n as f32;
        assert!(
            (mean - 0.4).abs() < 0.015,
            "neutral field color shifted: {mean}"
        );
    }
}
