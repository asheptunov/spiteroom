//! Only the front of the queue owns an inference input, even when the
//! photographer changes photos repeatedly during one model run.
use super::*;
use crate::{
    denoise_job::{run_job, Permit, MAX_PIXELS},
    denoise_reuse::Input,
};
use rpe_core::{denoise_color::DenoiseColor, raw::decode_editable, CpuRenderer, RenderParams};

fn failure(reason: &str) -> DenoiseFailure {
    DenoiseFailure::new(reason, "Try opening the photo again.", true)
}

pub(super) fn run(ticket: &Ticket, gate: &Arc<DenoiseGate>, dir: &Path) -> Output {
    let entry = &ticket.0;
    let owner = ticket.owner();
    let check = || {
        if ticket.canceled() {
            Err(failure("Denoise canceled."))
        } else if entry.file.is_none() || stamp(&owner.path) != entry.file {
            Err(failure("The original photo changed or is unavailable."))
        } else {
            Ok(())
        }
    };
    let _permit = loop {
        if ticket.canceled() {
            return Err(failure("Denoise canceled."));
        }
        if let Some(permit) = Permit::try_acquire(gate) {
            break permit;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    check()?;
    let decoded = decode_editable(&owner.path, owner.frame as usize)
        .map_err(|_| failure("Could not open the photo for AI Denoise."))?;
    check()?;
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.dng_lens_correction = entry.lens;
    rpe_core::develop::set_ai_denoise(&mut settings, true);
    if !entry.detail {
        settings.ai_denoise.input_version = rpe_core::V2Minor::V2_0;
    }
    let input = Input {
        catalog: owner.catalog.clone(),
        path: owner.path.clone(),
        frame: owner.frame,
        stamp: entry.file.expect("checked source"),
        lens: decoded.corrects_lens(&settings),
        detail: entry.detail,
    };
    let dims = rpe_core::render::camera_dimensions(&decoded);
    if dims.0.saturating_mul(dims.1) > MAX_PIXELS {
        return Err(failure("This photo is too large for AI Denoise."));
    }
    let color = DenoiseColor::new(&decoded.metadata);
    check()?;
    if entry.download.is_none() {
        if let Some(plate) = gate.plates.find(&input, dir, dims) {
            return Ok((plate, rpe_ai::denoise_store::stamp(dir)));
        }
    }
    let head = CpuRenderer::default()
        .ai_input(
            &decoded,
            &RenderParams::full(),
            &settings,
            Some(&entry.cancel),
        )
        .ok_or_else(|| failure("Could not prepare this photo for AI Denoise."))?;
    drop(decoded);
    let (plate, model) = run_job(
        dir,
        entry.download,
        entry.cancel.clone(),
        (head.camera_rgb(), dims, color),
        gate,
        |status| entry.result.lock().unwrap().status = status,
    )?;
    check()?;
    if model != rpe_ai::denoise_store::stamp(dir) {
        return Err(failure("The AI Denoise model changed during processing."));
    }
    gate.plates
        .publish(input, dir.to_owned(), model.clone(), &plate);
    Ok((plate, model))
}
