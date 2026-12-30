//! Suggest a starting edit by trying settings and measuring the result.
//!
//! Nothing here judges style. It corrects photos that are clearly too dark or
//! too bright, protects highlights, and finds how much noise reduction each
//! photo needs.

use anyhow::Result;
use rpe_catalog::Asset;
use rpe_core::render::{CpuRenderer, RenderParams, Renderer, WorkingImage};
use rpe_core::{DecodedRaw, DevelopSettings};

use crate::pixels::{Noise, Tone};

/// Size that brightness is judged at.
const TONE_SIZE: usize = 900;
/// Side of the full-resolution squares that noise is judged in.
const PATCH: usize = 224;
/// Grain at or below these levels is left alone.
const FINE_GRAIN: f32 = 2.2;
const FINE_COLOR: f32 = 1.6;

pub struct Suggestion {
    pub settings: DevelopSettings,
    pub before: Tone,
    pub after: Tone,
    pub noise_before: Noise,
    pub noise_after: Noise,
    /// Why each change was made, or why something was left alone.
    pub notes: Vec<String>,
}

pub fn suggest(asset: &Asset) -> Result<Suggestion> {
    let raw = rpe_core::raw::decode_editable(&asset.path, asset.frame_index as usize)?;
    let mut notes = Vec::new();
    let mut settings = asset.develop.clone();
    let trial = Trial::new(&raw)?;
    let before = trial.tone(&settings)?;
    let after = fix_tone(
        |s| trial.tone(s),
        &mut settings,
        before,
        is_dark_scene(asset),
        &mut notes,
    )?;
    let (noise_before, noise_after) = fix_noise(&raw, &mut settings, &mut notes)?;
    Ok(Suggestion {
        settings,
        before,
        after,
        noise_before,
        noise_after,
        notes,
    })
}

struct Trial<'a> {
    raw: &'a DecodedRaw,
    renderer: CpuRenderer,
    head: Option<WorkingImage>,
    params: RenderParams,
}

impl<'a> Trial<'a> {
    fn new(raw: &'a DecodedRaw) -> Result<Self> {
        let renderer = CpuRenderer::default();
        let params = RenderParams::for_max_dim(raw, TONE_SIZE);
        let head = renderer.working_image(raw, &params, None);
        Ok(Trial {
            raw,
            renderer,
            head,
            params,
        })
    }

    fn tone(&self, settings: &DevelopSettings) -> Result<Tone> {
        let mut settings = settings.clone();
        settings.ai_denoise.enabled = false;
        if let Some(head) = &self.head {
            let image = self
                .renderer
                .render_working_checked(head, self.raw, &settings, None)?;
            if let Some(image) = image {
                return Ok(Tone::of(&image.rgba));
            }
        }
        let out = self.renderer.render(self.raw, &settings, &self.params)?;
        Ok(Tone::of(&out.image.rgba))
    }
}

/// Night and stage photos are meant to be dark. The camera settings show how
/// much light there was.
fn is_dark_scene(asset: &Asset) -> bool {
    let m = &asset.metadata;
    match (m.aperture, m.shutter_speed, m.iso) {
        (Some(f), Some(t), Some(iso)) if f > 0.0 && t > 0.0 && iso > 0 => {
            (f * f / t).log2() - (iso as f64 / 100.0).log2() < 4.0
        }
        _ => false,
    }
}

pub(crate) fn fix_tone(
    tone: impl Fn(&DevelopSettings) -> Result<Tone>,
    settings: &mut DevelopSettings,
    before: Tone,
    dark_scene: bool,
    notes: &mut Vec<String>,
) -> Result<Tone> {
    let (dark, target) = if dark_scene { (0.12, 0.2) } else { (0.27, 0.4) };
    let mut now = before;
    let base = settings.exposure;
    if before.median < dark {
        // Brighten until the middle is right or the highlights start to go.
        let lift = search(2.5, |ev| {
            settings.exposure = base + ev;
            let t = tone(settings)?;
            Ok(t.median <= target && t.blown <= before.blown + 0.005)
        })?;
        now = settle_exposure(&tone, settings, base, lift, notes)?;
        if now.median < dark && settings.shadows == 0.0 {
            let lift = search(60.0, |v| {
                settings.shadows = v;
                let t = tone(settings)?;
                Ok(t.median <= dark && t.blown <= before.blown + 0.01)
            })?;
            settings.shadows = (lift / 5.0).floor() * 5.0;
            if settings.shadows > 0.0 {
                notes.push("Lifted shadows, because more exposure would lose highlights".into());
            }
            now = tone(settings)?;
        }
    } else if before.median > 0.72 || (before.blown > 0.04 && before.median > 0.5) {
        let drop = search(2.0, |ev| {
            settings.exposure = base - ev;
            Ok(tone(settings)?.median >= 0.52)
        })?;
        now = settle_exposure(&tone, settings, base, -drop, notes)?;
    }
    if now.blown > 0.005 && settings.highlights == 0.0 {
        let start = now.blown;
        for step in [-25.0, -50.0, -75.0] {
            settings.highlights = step;
            now = tone(settings)?;
            if now.blown <= 0.005 {
                break;
            }
        }
        if now.blown > 0.8 * start {
            settings.highlights = 0.0;
            now = tone(settings)?;
            notes.push("Some highlights are pure white and can't be recovered".into());
        } else {
            notes.push("Lowered highlights to bring back detail".into());
        }
    }
    Ok(now)
}

/// Go most of the way, so a photo keeps some of its original mood.
fn settle_exposure(
    tone: impl Fn(&DevelopSettings) -> Result<Tone>,
    settings: &mut DevelopSettings,
    base: f32,
    change: f32,
    notes: &mut Vec<String>,
) -> Result<Tone> {
    let change = (change * 0.85 * 20.0).round() / 20.0;
    settings.exposure = base;
    if change.abs() >= 0.2 {
        settings.exposure = base + change;
        let word = if change > 0.0 { "dark" } else { "bright" };
        notes.push(format!(
            "Was too {word}, so exposure changed by {change:+.2}"
        ));
    }
    tone(settings)
}

/// The largest value up to `max` that `fits`.
fn search(max: f32, mut fits: impl FnMut(f32) -> Result<bool>) -> Result<f32> {
    let (mut low, mut high) = (0.0, max);
    if fits(max)? {
        return Ok(max);
    }
    for _ in 0..7 {
        let mid = (low + high) / 2.0;
        if fits(mid)? {
            low = mid;
        } else {
            high = mid;
        }
    }
    Ok(low)
}

fn fix_noise(
    raw: &DecodedRaw,
    settings: &mut DevelopSettings,
    notes: &mut Vec<String>,
) -> Result<(Noise, Noise)> {
    let mut plain = settings.clone();
    plain.ai_denoise.enabled = false;
    plain.crop = None;
    plain.masks.clear();
    // Sharpening exaggerates grain, and would hide what noise reduction did.
    plain.set_slider("sharpen_amount", 0.0);
    let patches = flat_patches(raw, &plain)?;
    let measure = &|s: &DevelopSettings| noise_in(raw, s, &patches);
    let before = measure(&plain)?;
    if settings.ai_denoise.requested() {
        notes.push("Uses AI denoise, so noise reduction was left alone".into());
        return Ok((before, before));
    }
    if patches.is_empty() {
        notes.push("No plain area to judge noise in".into());
        return Ok((before, before));
    }
    let grain = reduce(&mut plain, before, &GRAIN, measure)?;
    let now = reduce(&mut plain, grain, &COLOR, measure)?;
    for (name, from, to, kind) in [
        ("luma_nr", settings.luma_nr, plain.luma_nr, "Grain"),
        ("color_nr", settings.color_nr, plain.color_nr, "Color noise"),
    ] {
        if from != to {
            settings.set_slider(name, to);
            notes.push(format!("{kind} is visible, so noise reduction is {to:.0}"));
        }
    }
    Ok((before, now))
}

/// One noise reduction slider and the noise it acts on.
struct Reducer {
    slider: &'static str,
    levels: &'static [f32],
    fine: f32,
    current: fn(&DevelopSettings) -> f32,
    left: fn(&Noise) -> f32,
}

const GRAIN: Reducer = Reducer {
    slider: "luma_nr",
    levels: &[10.0, 20.0, 30.0, 40.0, 50.0, 60.0],
    fine: FINE_GRAIN,
    current: |s| s.luma_nr,
    left: |n| n.luminance,
};
const COLOR: Reducer = Reducer {
    slider: "color_nr",
    levels: &[40.0, 60.0],
    fine: FINE_COLOR,
    current: |s| s.color_nr,
    left: |n| n.color,
};

/// Raise a slider until its noise is fine. A step that hardly helps is taken
/// back: what is left is then texture in the subject, not noise.
fn reduce(
    settings: &mut DevelopSettings,
    before: Noise,
    by: &Reducer,
    measure: impl Fn(&DevelopSettings) -> Result<Noise>,
) -> Result<Noise> {
    let mut now = before;
    for &level in by.levels {
        if (by.left)(&now) <= by.fine {
            break;
        }
        if (by.current)(settings) >= level {
            continue;
        }
        let mut tried = settings.clone();
        tried.set_slider(by.slider, level);
        let noise = measure(&tried)?;
        if (by.left)(&noise) > 0.95 * (by.left)(&now) {
            break;
        }
        (*settings, now) = (tried, noise);
    }
    Ok(now)
}
type Patch = (usize, usize);

fn render_patch(raw: &DecodedRaw, settings: &DevelopSettings, at: Patch) -> Result<Vec<u8>> {
    let params = RenderParams::for_region(at.0, at.1, PATCH, PATCH);
    Ok(CpuRenderer::default()
        .render(raw, settings, &params)?
        .image
        .rgba)
}

fn noise_in(raw: &DecodedRaw, settings: &DevelopSettings, patches: &[Patch]) -> Result<Noise> {
    let mut worst = Noise {
        luminance: 0.0,
        color: 0.0,
    };
    for at in patches {
        let noise = Noise::of(PATCH, PATCH, &render_patch(raw, settings, *at)?);
        worst.luminance = worst.luminance.max(noise.luminance);
        worst.color = worst.color.max(noise.color);
    }
    Ok(worst)
}

/// The smoothest areas of the photo. Texture elsewhere would read as noise.
fn flat_patches(raw: &DecodedRaw, settings: &DevelopSettings) -> Result<Vec<Patch>> {
    let [_, _, w, h] = raw
        .metadata
        .crop_area
        .or(raw.metadata.active_area)
        .unwrap_or([0, 0, raw.width as u32, raw.height as u32])
        .map(|v| v as usize);
    if w < PATCH * 5 || h < PATCH * 4 {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for row in 0..4 {
        for col in 0..5 {
            let at = (
                (w - PATCH) * (2 * col + 1) / 10,
                (h - PATCH) * (2 * row + 1) / 8,
            );
            let rgba = render_patch(raw, settings, at)?;
            let tone = Tone::of(&rgba);
            // Black and white areas hide noise.
            if tone.median > 0.08 && tone.median < 0.9 && rgba.len() == PATCH * PATCH * 4 {
                found.push((Noise::of(PATCH, PATCH, &rgba).luminance, at));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(found.into_iter().take(2).map(|(_, at)| at).collect())
}

#[cfg(test)]
#[path = "baseline_tests.rs"]
mod tests;
