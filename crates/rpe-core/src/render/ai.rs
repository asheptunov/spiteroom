//! AI Amount mixes brightness detail without reintroducing the sensor's
//! independent channel noise. The plate is independent of both NR stages.
use super::*;
use std::borrow::Cow;

/// Maximum camera allocation for any padded AI region, before or after lens warp.
pub(super) const NATIVE_MAX_PIXELS: usize = 4 * 1024 * 1024;

#[inline]
fn blend(source: [f32; 3], clean: [f32; 3], amount: f32, wb: [f32; 2]) -> [f32; 3] {
    if amount >= 1. {
        return clean;
    }
    // Measure brightness in the same as-shot neutral space as manual NR.
    // The display white balance remains editable after this operation.
    let luma = |p: [f32; 3]| (p[0] * wb[0] + 2. * p[1] + p[2] * wb[1]) * 0.25;
    let base = luma(clean);
    // A linear mix left too much grain at intermediate strengths (#693).
    // Fit the retained brightness residual to the ISO 5000 shadow sweep:
    // about 56%, 36% and 16% at Amount 30, 50 and 75 respectively.
    let residual = (1. - amount) / (1. + 0.8 * amount);
    let y = (base + (luma(source) - base) * residual).max(0.);
    // Fade towards neutral near black, where a single code value in the
    // 16-bit plate would otherwise determine the hue of a bright residual.
    let scale = y / base.max(8. / 65535.);
    let neutral = (y - base * scale).max(0.);
    [
        clean[0] * scale + neutral / wb[0],
        clean[1] * scale + neutral,
        clean[2] * scale + neutral / wb[1],
    ]
}

#[inline]
pub(super) fn pixel(
    head: &WorkingImage,
    settings: &DevelopSettings,
    x: usize,
    y: usize,
) -> [f32; 3] {
    let source = head.cam[y * head.width + x];
    let Some(plate) = &head.ai_plate else {
        return source;
    };
    let ai = settings.ai_denoise;
    if !ai.requested() {
        return source;
    }
    let clean = plate.sample(x, y);
    let amount = (ai.amount / 100.).clamp(0., 1.);
    if !ai.separate_chroma() {
        return std::array::from_fn(|c| source[c] + (clean[c] - source[c]) * amount);
    }
    let wb = head
        .denoise
        .as_ref()
        .map_or_else(|| head.ai_wb.unwrap_or([1.; 2]), |p| p.neutral_gains());
    blend(source, clean, amount, wb)
}

pub(super) fn has_manual(settings: &DevelopSettings) -> bool {
    settings.ai_denoise.requested()
        && settings.ai_denoise.separate_chroma()
        && (settings.luma_nr > 0. || settings.color_nr > 0.)
}

/// Only allocate a second head on explicit manual adjustment. The ordinary
/// AI path blends inline, including when dragging Amount. Never use the RAW
/// guide or its cached corrections for already denoised pixels.
pub(super) fn manual_input<'a>(
    head: &'a WorkingImage,
    settings: &DevelopSettings,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<Cow<'a, WorkingImage>> {
    if !has_manual(settings) || head.ai_plate.is_none() {
        return Some(Cow::Borrowed(head));
    }
    if is_cancelled(cancel) {
        return None;
    }
    let mut blended = blend_head(head, settings, cancel)?;
    if let Some(original) = head.denoise.as_ref() {
        let (w, h) = (head.width, head.height);
        let mut planes = denoise::DenoisePlanes::build(
            (0, 0, w, h),
            original.neutral_gains(),
            calib,
            |x, y| block_mean(&blended, x, y),
            cancel,
        )?;
        planes.set_noise_model(original.noise_model(), original.noise_v2_0());
        blended.denoise = Some(std::sync::Arc::new(planes));
    } else if head.ai_wb.is_none() || head.downsample == 1 {
        return None;
    }
    Some(Cow::Owned(blended))
}

pub(super) fn neutral_gains(raw: &DecodedRaw) -> [f32; 2] {
    let c = raw.metadata.wb_coeffs;
    let g = if c[1] > 1e-6 { c[1] } else { 1.0 };
    [(c[0] / g).clamp(0.1, 10.0), (c[2] / g).clamp(0.1, 10.0)]
}

pub(super) fn block_mean(head: &WorkingImage, x: usize, y: usize) -> [f32; 3] {
    mean_block(head, x, y, |x, y| head.cam[y * head.width + x])
}

pub(super) fn blended_block_mean(
    head: &WorkingImage,
    settings: &DevelopSettings,
    x: usize,
    y: usize,
) -> [f32; 3] {
    mean_block(head, x, y, |x, y| pixel(head, settings, x, y))
}

fn mean_block(
    head: &WorkingImage,
    x: usize,
    y: usize,
    sample: impl Fn(usize, usize) -> [f32; 3],
) -> [f32; 3] {
    let (w, h) = (head.width, head.height);
    let mut sum = [0.; 3];
    let mut count = 0.;
    for yy in y..(y + 4).min(h) {
        for xx in x..(x + 4).min(w) {
            let p = sample(xx, yy);
            for c in 0..3 {
                sum[c] += p[c];
            }
            count += 1.;
        }
    }
    sum.map(|v| v / count)
}

pub(super) fn blend_head(
    head: &WorkingImage,
    settings: &DevelopSettings,
    cancel: Option<&AtomicBool>,
) -> Option<WorkingImage> {
    let (w, h) = (head.width, head.height);
    let mut cam = vec![[0.; 3]; w * h];
    cam.par_chunks_mut(w).enumerate().try_for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return None;
        }
        for (x, value) in row.iter_mut().enumerate() {
            *value = pixel(head, settings, x, y);
        }
        Some(())
    })?;
    Some(WorkingImage {
        width: w,
        height: h,
        cam,
        denoise: None,
        auto_mask_references: Default::default(),
        ai_plate: None,
        ai_wb: head.ai_wb,
        demosaic: head.demosaic,
        downsample: head.downsample,
        full_dims: head.full_dims,
        origin: head.origin,
        highlight_cache: Default::default(),
        haze_cache: Default::default(),
        preview_filter: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::synth_raw;

    #[test]
    fn ai_denoise_retains_luminance_without_the_color_speckles() {
        let wb = [2., 1.5];
        let clean = [0.01, 0.02, 0.02 / 1.5];
        let mut last = 1.;
        for amount in [0.01, 0.30, 0.50, 0.75, 1.] {
            let mut energy = 0.;
            let mut chroma = 0.;
            for i in 0..256 {
                let y = if i % 2 == 0 { 0.024 } else { 0.016 };
                let tint = if i % 4 < 2 { 0.006 } else { -0.006 };
                let p = blend([(y + tint) / 2., y, (y - tint) / 1.5], clean, amount, wb);
                chroma += (2. * p[0] - 1.5 * p[2]).abs();
                energy += (p[1] - 0.02).abs();
                if amount == 1. {
                    assert_eq!(p, clean);
                }
            }
            assert!(chroma / 256. < 1e-6);
            let residual = energy / 256.;
            if amount == 0.01 {
                assert!(residual > 0.0035);
            }
            if amount == 0.5 {
                assert!((0.34..0.38).contains(&(residual / 0.004)));
            }
            assert!(residual < last);
            last = residual;
        }
        for target in [[0.; 3], [1. / 65535., 0., 0.], [1., 0., 0.]] {
            let p = blend([0.1; 3], target, 0.3, wb);
            assert!(p.iter().all(|v| v.is_finite() && *v >= 0. && *v <= 1.));
        }
    }

    #[test]
    fn ai_denoise_manual_controls_filter_the_blend_and_keep_the_plate() {
        let raw = synth_raw(96, 96, 1000, [1.; 4], None, |x, y| {
            100 + ((x * 31 + y * 17) % 60) as u16
        });
        let cpu = CpuRenderer::default();
        let mut s = DevelopSettings::default();
        s.upgrade_process();
        crate::develop::set_ai_denoise(&mut s, true);
        let mut head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
            .unwrap();
        let plate = AiPlate::new(
            96,
            96,
            (0..96 * 96)
                .map(|i| {
                    if i % 7 < 3 {
                        [4000, 5000, 6000]
                    } else {
                        [6000, 5000, 4000]
                    }
                })
                .collect(),
        )
        .unwrap();
        assert!(cpu.set_ai_plate(&mut head, Some(plate.clone())));
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let base = render(&s);
        assert!(matches!(
            manual_input(&head, &s, &cpu.calibration, None),
            Some(Cow::Borrowed(_))
        ));
        s.luma_nr = 50.;
        let luma = render(&s);
        assert_ne!(base.rgba, luma.rgba);
        s.color_nr = 25.;
        let both = render(&s);
        assert_ne!(luma.rgba, both.rgba);
        s.luma_nr = 0.;
        let color = render(&s);
        assert_ne!(base.rgba, color.rgba);
        s.ai_denoise.amount = 100.;
        assert_ne!(color.rgba, render(&s).rgba);
        let stop = AtomicBool::new(true);
        assert!(manual_input(&head, &s, &cpu.calibration, Some(&stop)).is_none());
        assert_eq!(head.ai_plate.as_ref(), Some(&plate));
        let old: crate::develop::AiDenoise =
            serde_json::from_str(r#"{"enabled":true,"amount":50}"#).unwrap();
        s.ai_denoise = old;
        let original = head.cam[0];
        let target = plate.sample(0, 0);
        assert_eq!(
            pixel(&head, &s, 0, 0),
            std::array::from_fn(|c| original[c] + (target[c] - original[c]) * 0.5)
        );
    }
    #[test]
    fn ai_denoise_new_edits_store_and_restore_the_previous_noise_controls() {
        let mut s = DevelopSettings {
            color_nr: 37.,
            luma_nr: 14.,
            ..Default::default()
        };
        crate::develop::set_ai_denoise(&mut s, true);
        assert_eq!((s.ai_denoise.amount, s.luma_nr, s.color_nr), (30., 0., 0.));
        s.set_slider("ai_denoise_amount", 0.);
        assert_eq!(s.ai_denoise.amount, 1.);
        s.set_slider("ai_denoise_amount", 115.);
        assert_eq!(s.ai_denoise.amount, 100.);
        s.color_nr = 21.;
        crate::develop::set_ai_denoise(&mut s, true);
        assert_eq!(s.color_nr, 21.);
        let mut loaded = DevelopSettings::from_json(&s.to_json().unwrap()).unwrap();
        assert_eq!(s, loaded);
        crate::develop::set_ai_denoise(&mut loaded, false);
        assert_eq!((loaded.luma_nr, loaded.color_nr), (14., 37.));
        assert!(!loaded.ai_denoise.requested());
    }
}
