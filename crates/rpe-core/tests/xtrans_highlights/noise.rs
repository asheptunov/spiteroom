//! Camera samples near sensor white must remain reliable evidence after
//! manual noise reduction has moved the green channel below the shoulder.
use super::*;
use std::sync::atomic::AtomicBool;

fn noisy_cloud(amount: f32) -> DecodedRaw {
    raw([1.85, 1., 2.05], 15360, |x, y| {
        // Chroma fluctuations span multiple photosites. Some greens
        // clip and others stop just short within each 6x6 block.
        let chroma = amount * noise(x / 3, y / 3);
        [0.875 + chroma, 0.995 + 0.009 * noise(x, y), 0.79 + chroma]
    })
}

fn cloud_edit(revision: Rev, color_nr: f32) -> DevelopSettings {
    DevelopSettings {
        color_nr,
        protect_color_fringes: true,
        ..edit(revision)
    }
}

// Largest extra adjacent green step introduced by Color noise reduction.
// The plate is noisy by construction, so measure against the same edge
// in the unfiltered render, horizontally and vertically.
fn extra_step(before: &RenderedImage, after: &RenderedImage) -> u8 {
    let mut worst = 0;
    let (w, h) = (before.width, before.height);
    for y in 3..h - 3 {
        for x in 3..w - 3 {
            let i = 4 * (y * w + x) + 1;
            for j in [i - 4, i - 4 * w] {
                let delta = |img: &RenderedImage| img.rgba[i].abs_diff(img.rgba[j]);
                worst = worst.max(delta(after).saturating_sub(delta(before)));
            }
        }
    }
    worst
}

#[test]
fn color_noise_reduction_keeps_near_clipped_green_continuous() {
    let cpu = CpuRenderer::default();
    for amount in [0.03, 0.06, 0.10] {
        let plate = noisy_cloud(amount);
        for ds in [1, 2, 3, 4, 5, 6, 8] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let head = cpu.working_image(&plate, &params, None).unwrap();
            let render = |rev, color| {
                cpu.render_working(&head, &plate, &cloud_edit(rev, color), None)
                    .unwrap()
            };
            let unfiltered = render(Rev::LocalContrastV3, 0.);
            let filtered = render(Rev::LocalContrastV3, 25.);
            let delta = extra_step(&unfiltered, &filtered);
            assert!(delta <= 3, "1/{ds} noise {amount} introduced {delta}");
            assert!(filtered != unfiltered, "Color must still filter the pixels");
            if amount == 0.10 && matches!(ds, 1 | 3 | 4) {
                // The saved revision still measures clipping on filtered
                // samples and must reproduce the earlier transition.
                let prior = render(Rev::LocalContrastV2, 0.);
                assert_eq!(prior, unfiltered);
                assert!(extra_step(&prior, &render(Rev::LocalContrastV2, 25.)) > 10);
            }
        }
    }
}

#[test]
fn replay_preserves_prior_noise_response_on_the_same_head() {
    let cpu = CpuRenderer::default();
    let plate = noisy_cloud(0.10);
    let params = RenderParams {
        downsample: 3,
        region: None,
    };
    let head = cpu.working_image(&plate, &params, None).unwrap();
    let original = head.camera_rgb().to_vec();
    for rev in [
        Rev::Global,
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
        Rev::LocalContrastV7,
        Rev::LocalContrastV8,
    ] {
        let saved = cloud_edit(rev, 25.);
        let prior = cpu.render(&plate, &saved, &params).unwrap().image;
        let mut loaded = DevelopSettings::from_json(&saved.to_json().unwrap()).unwrap();
        loaded.set_adaptive_tone(true);
        assert_eq!(loaded, saved);
        loaded.exposure += 0.25;
        assert_eq!(loaded.adaptive_tone_version, rev);
        loaded.exposure -= 0.25;
        let mut fresh = loaded.clone();
        fresh.set_adaptive_tone(false);
        fresh.set_adaptive_tone(true);
        assert_eq!(fresh.adaptive_tone_version, Rev::LocalContrastV10);
        let stopped = AtomicBool::new(true);
        assert!(cpu
            .render_working(&head, &plate, &fresh, Some(&stopped))
            .is_none());
        let render = |s: &DevelopSettings| cpu.render_working(&head, &plate, s, None).unwrap();
        let current = render(&fresh);
        // V8 was the last revision sharing V3's weighted donor search.
        let mut weighted = fresh.clone();
        weighted.adaptive_tone_version = Rev::LocalContrastV8;
        assert_eq!(
            render(&weighted) == prior,
            matches!(
                rev,
                Rev::LocalContrastV3
                    | Rev::LocalContrastV4
                    | Rev::LocalContrastV5
                    | Rev::LocalContrastV6
                    | Rev::LocalContrastV7
                    | Rev::LocalContrastV8
            )
        );
        assert_eq!(render(&loaded), prior);
        assert_eq!(render(&fresh), current);
        assert_eq!(head.camera_rgb(), original.as_slice());
    }
}
