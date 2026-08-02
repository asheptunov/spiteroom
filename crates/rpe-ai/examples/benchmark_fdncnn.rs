use std::path::PathBuf;
use std::time::Instant;

use rpe_ai::fdncnn::Fdncnn;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: benchmark_fdncnn MODEL")?,
    );
    let denoiser = Fdncnn::load(model)?;
    let input = vec![0.5f32; 3 * 256 * 256];
    let started = Instant::now();
    let output = denoiser.infer(&input, 25.0 / 255.0)?;
    println!(
        "inference_ms={} output_values={}",
        started.elapsed().as_millis(),
        output.len()
    );
    Ok(())
}
