use std::path::PathBuf;
use std::time::Instant;

use ort::session::Session;
use ort::value::Tensor;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let model = PathBuf::from(
        args.next()
            .ok_or("usage: benchmark_scunet MODEL [cpu|coreml] [side] [channels]")?,
    );
    let provider = args
        .next()
        .and_then(|value| value.into_string().ok())
        .unwrap_or_else(|| "cpu".to_owned());
    let side = args
        .next()
        .map(|value| value.to_string_lossy().parse::<usize>())
        .transpose()?
        .unwrap_or(512);
    let channels = args
        .next()
        .map(|value| value.to_string_lossy().parse::<usize>())
        .transpose()?
        .unwrap_or(3);

    let load_started = Instant::now();
    let mut builder = Session::builder()?;
    if provider == "coreml" {
        #[cfg(target_os = "macos")]
        {
            builder = builder.with_execution_providers([ort::ep::CoreML::default().build()])?;
        }
        #[cfg(not(target_os = "macos"))]
        return Err("Core ML requires macOS".into());
    } else if provider != "cpu" {
        return Err(format!("unknown provider {provider:?}; expected cpu or coreml").into());
    }
    let mut session = builder.commit_from_file(&model)?;
    let load_elapsed = load_started.elapsed();

    let mut chw = vec![0.0f32; channels * side * side];
    for (index, value) in chw.iter_mut().enumerate() {
        *value = ((index * 37 % 997) as f32 / 996.0).clamp(0.0, 1.0);
    }
    let input_name = session.inputs()[0].name().to_owned();
    let inference_started = Instant::now();
    let tensor = Tensor::from_array(([1usize, channels, side, side], chw))?;
    let outputs = if session.inputs().len() == 1 {
        session.run(ort::inputs![input_name.as_str() => tensor])?
    } else {
        let sigma_name = session.inputs()[1].name().to_owned();
        let sigma =
            Tensor::from_array(([1usize, 1, side, side], vec![25.0f32 / 255.0; side * side]))?;
        session.run(ort::inputs![input_name.as_str() => tensor, sigma_name.as_str() => sigma])?
    };
    let inference_elapsed = inference_started.elapsed();
    let (_shape, output) = outputs[0].try_extract_tensor::<f32>()?;

    println!(
        "provider={provider} load_ms={} inference_ms={} output_values={}",
        load_elapsed.as_millis(),
        inference_elapsed.as_millis(),
        output.len()
    );
    Ok(())
}
