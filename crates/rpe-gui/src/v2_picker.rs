//! Neutral point sampler for the displayed, edited RGB preview.
use super::*;
fn key() -> Id {
    Id::new("neutral point")
}
pub(crate) fn button(ui: &mut Ui, id: AssetId) {
    if v2::icon(ui, "Pick a neutral area in the photo", "dropper").clicked() {
        ui.ctx().data_mut(|d| {
            if d.get_temp::<AssetId>(key()) == Some(id) {
                d.remove::<AssetId>(key());
            } else {
                d.insert_temp(key(), id);
            }
        });
    }
}
pub(crate) fn pick(app: &mut RpeApp, ctx: &Context, response: &egui::Response) -> bool {
    let Some(id) = ctx.data(|d| d.get_temp::<AssetId>(key())) else {
        return false;
    };
    let clicked = response.clicked();
    let invalid = app.session.active_id() != Some(id)
        || app.mask_edit().is_some()
        || app.crop_edit().is_some()
        || app.comparison().display() != DisplayImage::After
        || app.comparison().shell != ComparisonShell::Single
        || ctx.input(|i| i.pointer.secondary_clicked());
    if invalid || clicked {
        ctx.data_mut(|d| {
            d.remove::<AssetId>(key());
        });
    }
    if invalid {
        return false;
    }
    if response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if clicked {
        if let Some((temperature, tint)) = sample(app, ctx, id, response) {
            app.develop.working_mut().white_balance = WhiteBalance::Custom { temperature, tint };
            app.stage_working(DevelopAction::Auto);
            app.commit_edit();
        } else {
            app.status = "Choose an unclipped neutral patch after the preview renders.".into();
        }
    }
    true
}
fn sample(app: &RpeApp, ctx: &Context, id: AssetId, r: &egui::Response) -> Option<(f32, f32)> {
    let photo = crate::ui_preview::photo_rect(ctx)?;
    let pos = r.interact_pointer_pos().filter(|p| photo.contains(*p))?;
    let asset = app.asset(id)?;
    let (w, h, buf) =
        app.preview_state
            .preview()
            .rgba_for(id, app.develop.working_version?, &asset.path)?;
    let uv = (pos - photo.min) / photo.size();
    let (x, y) = ((uv.x * w as f32) as usize, (uv.y * h as f32) as usize);
    let mut sum = [0.; 3];
    for j in y.saturating_sub(2)..(y + 3).min(h) {
        for i in x.saturating_sub(2)..(x + 3).min(w) {
            let p = &buf[(j * w + i) * 4..][..3];
            if p.iter().any(|v| *v < 5 || *v > 250) {
                continue;
            }
            for k in 0..3 {
                sum[k] += egui::ecolor::linear_f32_from_gamma_u8(p[k]);
            }
        }
    }
    if sum[1] <= 0. {
        return None;
    }
    let c = asset.metadata.wb_coeffs;
    let m = &asset.metadata.color_matrix;
    let gains = match app.develop.working().white_balance {
        WhiteBalance::AsShot => [c[0], c[1], c[2]],
        WhiteBalance::Custom { temperature, tint } => {
            rpe_core::color::wb_multipliers_for(m, temperature, tint)
        }
    };
    let corrected = neutral_gains(gains, sum);
    let (t, tint) = rpe_core::color::estimate_temp_tint(m, corrected);
    let (t, tint) = rpe_core::calibration::Calibration::default().as_shot_wb_label(t, tint);
    Some((t.clamp(2000., 50000.), tint.clamp(-150., 150.)))
}

fn neutral_gains(gains: [f32; 3], channels: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|k| gains[k] * channels[1] / channels[k])
}
#[test]
fn neutral_patch_keeps_gains_and_warm_patch_cools() {
    let gains = [2., 1., 1.5];
    assert_eq!(neutral_gains(gains, [0.5; 3]), gains);
    assert_eq!(neutral_gains(gains, [1., 0.5, 0.25]), [1., 1., 3.]);
}
