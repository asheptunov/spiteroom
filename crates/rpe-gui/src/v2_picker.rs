//! Neutral point sampler for the displayed, edited RGB preview.
use super::*;
fn key() -> Id {
    Id::new("neutral point")
}
pub(crate) fn button(ui: &mut Ui, id: AssetId) {
    let active = ui.ctx().data(|d| d.get_temp::<AssetId>(key()) == Some(id));
    if active {
        if v2::icon(ui, "Cancel white balance picker", "empty-dropper").clicked() {
            cancel(ui.ctx());
        }
    } else if v2::icon(ui, "Pick a neutral area in the photo", "dropper").clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(key(), id));
    }
}
pub(crate) fn cancel(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<AssetId>(key()).is_some())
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
    if response.hovered() && !clicked {
        if let Some(pos) = ctx.pointer_hover_pos() {
            cursor(ctx, pos);
            if let Some((w, h, buf, x, y)) = patch(app, ctx, id, pos) {
                loupe(ctx, pos, w, h, buf, x, y);
            }
        }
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
type Patch<'a> = (usize, usize, &'a [u8], usize, usize);

fn pixel(photo: egui::Rect, pos: egui::Pos2, w: usize, h: usize) -> Option<(usize, usize)> {
    if !photo.contains(pos) || !photo.is_positive() || w == 0 || h == 0 {
        return None;
    }
    let uv = (pos - photo.min) / photo.size();
    Some((
        ((uv.x * w as f32) as usize).min(w - 1),
        ((uv.y * h as f32) as usize).min(h - 1),
    ))
}

// The preview and the final sample use exactly the same zoomed image mapping.
pub(crate) fn patch<'a>(
    app: &'a RpeApp,
    ctx: &Context,
    id: AssetId,
    pos: egui::Pos2,
) -> Option<Patch<'a>> {
    let photo = crate::ui_preview::photo_rect(ctx)?;
    let asset = app.asset(id)?;
    let preview = app.preview_state.preview();
    let version = app.develop.working_version?;
    let base = preview.texture_for(id, version, &asset.path)?;
    if let Some((patch, rect)) =
        crate::develop_preview::native::patch_for(preview, base.id(), photo)
    {
        let image = &patch.img;
        if let Some((x, y)) = pixel(rect, pos, image.width, image.height) {
            return Some((image.width, image.height, &image.rgba, x, y));
        }
    }
    let (w, h, buf) = preview.rgba_for(id, version, &asset.path)?;
    let (x, y) = pixel(photo, pos, w, h)?;
    Some((w, h, buf, x, y))
}

fn cursor(ctx: &Context, pos: egui::Pos2) {
    use egui::{vec2, Shape, Stroke};
    ctx.set_cursor_icon(egui::CursorIcon::None);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, key()));
    let tip = pos + vec2(2., -2.);
    let point = |x, y| tip + vec2(x, y);
    for (ink, extra) in [(Color32::BLACK, 2.), (Color32::WHITE, 0.)] {
        let stroke = Stroke::new(1.6 + extra, ink);
        p.add(Shape::line(
            vec![
                tip,
                point(2., -6.),
                point(14., -18.),
                point(18., -14.),
                point(6., -2.),
                tip,
            ],
            stroke,
        ));
        p.line_segment([point(11., -19.), point(19., -11.)], stroke);
        p.line_segment(
            [point(16., -16.), point(21., -21.)],
            Stroke::new(5. + extra, ink),
        );
    }
}

fn loupe(ctx: &Context, pos: egui::Pos2, w: usize, h: usize, buf: &[u8], x: usize, y: usize) {
    use egui::{vec2, Rect, Stroke, StrokeKind, Vec2};
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, key()));
    let bounds = ctx.content_rect();
    let center = pos
        + vec2(
            if bounds.right() - pos.x > 147. {
                87.
            } else {
                -87.
            },
            if pos.y - bounds.top() > 134. {
                -74.
            } else {
                74.
            },
        );
    let square = |side| Rect::from_center_size(center, Vec2::splat(side));
    p.rect_filled(square(117.), 9, Color32::from_gray(20));
    // 11x11 actual preview pixels. Outline the same 5x5 patch that
    // contributes to the white balance estimate, including at image edges.
    for j in y.saturating_sub(5)..(y + 6).min(h) {
        for i in x.saturating_sub(5)..(x + 6).min(w) {
            let rgb = &buf[(j * w + i) * 4..];
            let offset = vec2(i as f32 - x as f32, j as f32 - y as f32) * 10.;
            p.rect_filled(
                square(10.).translate(offset),
                0,
                Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
            );
        }
    }
    for side in [10., 50.] {
        p.rect_stroke(
            square(side),
            0,
            Stroke::new(2.5, Color32::BLACK),
            StrokeKind::Middle,
        );
        p.rect_stroke(
            square(side),
            0,
            Stroke::new(1., Color32::WHITE),
            StrokeKind::Middle,
        );
    }
}

fn sample(app: &RpeApp, ctx: &Context, id: AssetId, r: &egui::Response) -> Option<(f32, f32)> {
    let asset = app.asset(id)?;
    let (w, h, buf, x, y) = patch(app, ctx, id, r.interact_pointer_pos()?)?;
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

#[test]
fn picker_only_owns_escape_while_armed() {
    let ctx = Context::default();
    ctx.data_mut(|d| d.insert_temp(key(), 12 as AssetId));
    assert!(cancel(&ctx));
    assert!(!cancel(&ctx));
}

#[test]
fn zoomed_picker_maps_photo_edges_and_ignores_the_table() {
    let photo = egui::Rect::from_min_max(egui::pos2(-30., 30.), egui::pos2(150., 110.));
    assert_eq!(pixel(photo, photo.center(), 90, 40), Some((45, 20)));
    assert_eq!(pixel(photo, photo.max, 90, 40), Some((89, 39)));
    assert_eq!(pixel(photo, egui::Pos2::ZERO, 90, 40), None);
}

#[test]
fn grade_choices_fit_the_adjust_panel() {
    use egui_kittest::{kittest::Queryable, Harness};
    let mut h = Harness::new_ui(|ui| {
        if !v2::enabled(ui.ctx()) {
            v2::enable(ui.ctx(), true);
        }
        ui.set_width(385.);
        crate::color_grading_controls(
            ui,
            &mut ColorGrade::default(),
            &mut GradeBand::Shadows,
            false,
        );
    });
    h.run_steps(4);
    assert_eq!(
        h.get_by_label("Global").rect().top(),
        h.get_by_label("Shadows").rect().top()
    );
}
