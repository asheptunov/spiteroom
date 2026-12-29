use super::*;
use std::path::Path;

pub(crate) struct ExportInput<'a> {
    pub progress: &'a dyn Fn(DenoiseStatus),
    pub photo: Option<Input>,
    pub cancel: Arc<AtomicBool>,
}

/// A preview may finish while export waits for the model. Check again under the permit.
pub(crate) fn export_plate(
    gate: &Arc<DenoiseGate>,
    dir: &Path,
    head: &WorkingImage,
    metadata: &ImageMetadata,
    request: ExportInput<'_>,
) -> Result<AiPlate, String> {
    let dims = (head.width, head.height);
    if dims.0.saturating_mul(dims.1) > MAX_PIXELS {
        return Err("This photo is too large for AI denoise.".into());
    }
    let reuse = || gate.plates.find(request.photo.as_ref()?, dir, dims);
    if let Some(plate) = reuse() {
        return Ok(plate);
    }
    (request.progress)(DenoiseStatus::Pending);
    let _permit = loop {
        if request.cancel.load(Ordering::Relaxed) {
            return Err("Export cancelled.".into());
        }
        if let Some(permit) = Permit::try_acquire(gate) {
            break permit;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    };
    if let Some(plate) = reuse() {
        return Ok(plate);
    }
    run_job(
        dir,
        None,
        request.cancel,
        (head.camera_rgb(), dims, DenoiseColor::new(metadata)),
        gate,
        request.progress,
    )
    .map(|(plate, model)| {
        if let Some(input) = request.photo {
            gate.plates.publish(input, dir.to_owned(), model, &plate);
        }
        plate
    })
    .map_err(|failure| format!("{} Check Denoise in Develop.", failure.reason))
}
