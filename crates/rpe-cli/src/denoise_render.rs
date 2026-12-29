use anyhow::{anyhow, Context, Result};
use rpe_ai::{denoise::Model, denoise_store, denoise_tiles};
use rpe_core::{
    denoise_color::DenoiseColor, AiPlate, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams,
};

pub(super) fn plate(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    params: &RenderParams,
    settings: &DevelopSettings,
) -> Result<AiPlate> {
    if params.downsample != 1 {
        return Err(anyhow!(
            "AI denoise requires full-resolution rendering; omit --max-dim"
        ));
    }
    let dir = std::env::var_os("RPE_DENOISE_MODELS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(denoise_store::models_dir);
    let path = denoise_store::verified(&dir).with_context(|| {
        format!(
            "AI denoise model is missing or invalid in {}; download it through Develop → Denoise",
            dir.display()
        )
    })?;
    let mut model = Model::load(&path, false).context("loading AI denoise runtime")?;
    let working = renderer
        .ai_input(raw, params, settings, None)
        .ok_or_else(|| anyhow!("denoise head canceled"))?;
    let color = DenoiseColor::new(&raw.metadata);
    let pixels = denoise_tiles::run_cached(
        &mut model,
        working.camera_rgb(),
        (working.width, working.height),
        |p| color.prepare(p),
        |s, prepared, p| color.decode_prepared(s, prepared, p),
        || false,
        |p| eprintln!("AI denoise: {}/{} tiles", p.completed, p.total),
    )?;
    AiPlate::new(working.width, working.height, pixels)
        .ok_or_else(|| anyhow!("invalid denoise result"))
}
