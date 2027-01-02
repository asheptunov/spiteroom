use super::cache::SelectionKey;
use super::{AiTarget, SelectionCache, SubjectMsg, SubjectPhase};
use rpe_core::{raw::decode_editable, DevelopSettings, MaskGeometry, RenderParams, Renderer};
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Mutex;

const INFER_MAX_DIM: usize = 1024;

#[cfg(not(test))]
use rpe_ai::fetch::selection_models_dir as models_dir;

#[cfg(test)]
pub(super) fn models_dir() -> PathBuf {
    crate::app_paths::data_dir().join("models")
}

/// The whole job, run on the worker thread. Fetches the model on first use
/// (pinned SHA-256, atomic finalize — see `rpe_ai::fetch`), renders the final
/// frame, segments, and bakes the coverage into a raster geometry.
pub(crate) fn run_subject_job(
    (path, frame): (&std::path::Path, u32),
    catalog: Option<&std::path::Path>,
    settings: &DevelopSettings,
    ai: AiTarget,
    cache: &Mutex<SelectionCache>,
    send: &impl Fn(SubjectMsg),
) -> Result<MaskGeometry, String> {
    use rpe_ai::{SemanticBackend, SubjectBackend};

    let dir = models_dir();
    // Each target picks its own model; the fetch/load/render/segment shape is
    // identical either way.
    let spec = match ai {
        AiTarget::Subject | AiTarget::Background => rpe_ai::SUBJECT_MODEL,
        AiTarget::Semantic(_) => rpe_ai::SEMANTIC_MODEL,
    };
    send(SubjectMsg::Phase(SubjectPhase::Rendering));
    let decoded = decode_editable(path, frame as usize).map_err(|e| e.to_string())?;
    let params = RenderParams::for_max_dim(&decoded, INFER_MAX_DIM);
    let out = rpe_catalog::dcp::renderer_for(catalog, &decoded, path, settings)
        .map_err(|e| e.to_string())?
        .render(&decoded, settings, &params)
        .map_err(|e| e.to_string())?;
    let img = &out.image;
    // RGBA → tightly-packed RGB for the model.
    let mut rgb = Vec::with_capacity(img.width * img.height * 3);
    for px in img.rgba.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }

    let key = SelectionKey::new(ai, &spec, img.width, img.height, &rgb);
    if let Some(geometry) = cache.lock().ok().and_then(|mut cache| cache.get(&key)) {
        return Ok(geometry);
    }

    if !rpe_ai::fetch::is_fetched(&spec, &dir) {
        send(SubjectMsg::Phase(SubjectPhase::Fetching {
            downloaded: 0,
            total: spec.bytes,
        }));
        // Report at ~1% granularity: every 64 KiB chunk would be thousands of
        // repaints for a 176 MB model.
        let mut last_pct = u64::MAX;
        rpe_ai::fetch::fetch_model(
            &ureq::Agent::new_with_defaults(),
            &spec,
            &dir,
            |p: rpe_ai::fetch::Progress| {
                let pct = (p.downloaded * 100).checked_div(p.total).unwrap_or(0);
                if pct != last_pct {
                    last_pct = pct;
                    send(SubjectMsg::Phase(SubjectPhase::Fetching {
                        downloaded: p.downloaded,
                        total: p.total,
                    }));
                }
            },
        )
        .map_err(|e| e.to_string())?;
    }

    send(SubjectMsg::Phase(SubjectPhase::Loading));
    let model_path = rpe_ai::fetch::model_path(&spec, &dir);
    // Load eagerly per job, as Select Subject already does: session build is the
    // expensive part, but a mask is a one-shot user action, not a hot path.
    let mut loaded = match ai {
        AiTarget::Subject | AiTarget::Background => LoadedModel::Subject(Box::new(
            rpe_ai::SubjectModel::load(&model_path, spec.side).map_err(|e| e.to_string())?,
        )),
        AiTarget::Semantic(_) => LoadedModel::Semantic(Box::new(
            rpe_ai::SemanticModel::load(&model_path, spec.side, spec.mean, spec.std)
                .map_err(|e| e.to_string())?,
        )),
    };

    send(SubjectMsg::Phase(SubjectPhase::Segmenting));
    let cov = match (&mut loaded, ai) {
        (LoadedModel::Subject(m), _) => m.segment(&rgb, img.width, img.height),
        (LoadedModel::Semantic(m), AiTarget::Semantic(t)) => {
            m.segment_classes(&rgb, img.width, img.height, t.classes())
        }
        // Unreachable: `loaded` is chosen from `ai` a few lines above.
        (LoadedModel::Semantic(_), other) => {
            return Err(format!("{} does not use the semantic model", other.label()))
        }
    }
    .map_err(|e| e.to_string())?;

    let (w, h) = (cov.width as u32, cov.height as u32);
    let source = Some(ai.raster_source());
    let geometry = if matches!(ai, AiTarget::Background) {
        // Select Background: the complement of the subject.
        MaskGeometry::raster_from_coverage_inverted_with_source(w, h, &cov.data, source)
    } else {
        MaskGeometry::raster_from_coverage_with_source(w, h, &cov.data, source)
    };
    if let Ok(mut cache) = cache.lock() {
        cache.insert(key, geometry.clone());
    }
    Ok(geometry)
}

/// The concrete model a job loaded, so the segment step can dispatch without
/// boxing behind a shared trait the two backends don't have.
enum LoadedModel {
    Subject(Box<rpe_ai::SubjectModel>),
    Semantic(Box<rpe_ai::SemanticModel>),
}
