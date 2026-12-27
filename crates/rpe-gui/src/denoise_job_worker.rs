use super::{DenoiseFailure, DenoiseGate, DenoiseStatus};
use rpe_ai::{
    denoise::{self, Model},
    denoise_store, denoise_tiles, fetch,
};
use rpe_core::{denoise_color::DenoiseColor, AiPlate};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
pub(crate) fn run_job(
    dir: &std::path::Path,
    download: Option<super::Download>,
    cancel: Arc<AtomicBool>,
    image: (&[[f32; 3]], (usize, usize), DenoiseColor),
    gate: &DenoiseGate,
    send: impl Fn(DenoiseStatus),
) -> Result<(AiPlate, Vec<crate::denoise_recent::Stamp>), DenoiseFailure> {
    let (input, dims, color) = image;
    let canceled = || cancel.load(Ordering::Relaxed);
    if let Some(request) = download {
        *gate.session.lock().map_err(|e| {
            DenoiseFailure::new(
                "The denoise session could not be recovered.",
                e.to_string(),
                true,
            )
        })? = Default::default();
        let total = match request {
            super::Download::Model => denoise::GRAPH.bytes + denoise::WEIGHTS.bytes,
            super::Download::Acceleration => denoise_store::download_bytes(),
        };
        let mut previous = 0;
        for spec in [denoise::WEIGHTS, denoise::GRAPH] {
            if canceled() {
                return Err(DenoiseFailure::new(
                    "Denoise canceled.",
                    "Choose Retry.",
                    true,
                ));
            }
            if fetch::verify_model(&spec, dir).is_err() {
                let agent: ureq::Agent = ureq::Agent::config_builder()
                    .timeout_global(Some(std::time::Duration::from_secs(120)))
                    .build()
                    .into();
                fetch::fetch_model_cancellable(
                    &agent,
                    &spec,
                    dir,
                    |p| {
                        send(DenoiseStatus::Downloading {
                            downloaded: previous + p.downloaded,
                            total,
                        })
                    },
                    canceled,
                )
                .map_err(|e| {
                    DenoiseFailure::download(
                        "The denoise model could not be downloaded or verified.",
                        e.to_string(),
                        true,
                    )
                })?;
            }
            previous += spec.bytes;
        }
        #[cfg(windows)]
        if request == super::Download::Acceleration && rpe_ai::rtx_store::eligible() {
            rpe_ai::rtx_store::download(
                dir,
                |done, _| {
                    send(DenoiseStatus::Downloading {
                        downloaded: previous + done,
                        total,
                    })
                },
                canceled,
            )
            .map_err(|e| DenoiseFailure {
                download: Some(super::Download::Acceleration),
                ..DenoiseFailure::new(
                    "NVIDIA denoise acceleration could not be downloaded or verified.",
                    e,
                    true,
                )
            })?;
        }
    }
    let path = denoise_store::verified(dir).map_err(|e| {
        DenoiseFailure::new(
            "The denoise model is missing or damaged.",
            e.to_string(),
            true,
        )
    })?;
    if canceled() {
        return Err(DenoiseFailure::new(
            "Denoise canceled.",
            "Choose Retry.",
            true,
        ));
    }
    send(DenoiseStatus::Loading);
    let mut session = gate.session.lock().map_err(|e| {
        DenoiseFailure::new(
            "The denoise session could not be recovered.",
            e.to_string(),
            true,
        )
    })?;
    let stamp = denoise_store::stamp(dir);
    let model = session
        .acquire((path.clone(), stamp.clone()), |allow_rtx| {
            Model::load_cancellable(&path, false, allow_rtx, cancel.clone())
        })
        .map_err(|e| {
            DenoiseFailure::new(
                "The denoise model or runtime could not be loaded.",
                e.to_string(),
                true,
            )
        })?;
    model.set_cancel(cancel.clone());
    let provider = model.provider.clone();
    let isolated = model.is_isolated();
    #[cfg(feature = "stress-harness")]
    gate.runs.fetch_add(1, Ordering::Relaxed);
    let pixels = denoise_tiles::run_cached(
        model,
        input,
        dims,
        |p| color.prepare(p),
        |s, prepared, p| color.decode_prepared(s, prepared, p),
        canceled,
        |p| {
            send(DenoiseStatus::Processing {
                completed: p.completed,
                total: p.total,
                provider: provider.clone(),
            })
        },
    );
    let pixels = match pixels {
        Ok(pixels) => pixels,
        Err(error) => {
            session.discard(isolated && !canceled());
            return Err(DenoiseFailure::new(
                "AI denoise processing failed.",
                error.to_string(),
                true,
            ));
        }
    };
    if canceled() {
        session.discard(false);
        return Err(DenoiseFailure::new(
            "Denoise canceled.",
            "Choose Retry.",
            true,
        ));
    }
    AiPlate::new(dims.0, dims.1, pixels)
        .map(|plate| (plate, stamp))
        .ok_or_else(|| {
            DenoiseFailure::new(
                "AI denoise produced an invalid image.",
                "Choose Retry.",
                true,
            )
        })
}
