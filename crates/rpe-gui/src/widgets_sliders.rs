//! slider widgets, color-grading controls and fine-adjust mapping
//!
//! A `#[path]` sibling of the crate root (see #386): moved out of `lib.rs` to
//! keep it under the file-size budget. `use super::*;` re-imports the root's
//! shared imports so references resolve unchanged.

use super::*;

/// One-line hover description for a develop-panel slider, keyed by its label.
/// Every label passed to [`slider`]/[`slider_with_response`] must have an
/// entry here — `slider_description_is_complete` (in `mod smoke`) renders the
/// full develop and masking panels and fails if any rendered slider's label
/// falls through to `None`, so a new control can't ship without a tooltip.
/// Format: `"<Name> — <what it does>"`.
pub(crate) fn slider_description(label: &str) -> Option<&'static str> {
    Some(match label {
"Quality" => "Quality — controls JPEG fidelity and exported file size.",
        "Temp (K)" => "Temp (K) — white balance color temperature in Kelvin",
        // Shared by the global WB panel and the mask panel's relative shift;
        // the two never render together, so one entry serves both.
        "Tint" => "Tint — green↔magenta white-balance shift",
        "Temp" => "Temp — warms or cools the masked area (blue↔yellow)",
        "Hue" => "Hue — rotates the masked area's colors around the color wheel",
        "Exposure" => "Exposure — overall brightness in stops",
        "Contrast" => "Contrast — spread between midtone highlights and shadows",
        "Highlights" => "Highlights — recovers or darkens the brightest tones",
        "Shadows" => "Shadows — lifts or deepens the darkest tones",
        "Whites" => "Whites — sets the white clipping point",
        "Blacks" => "Blacks — sets the black clipping point",
        "Vibrance" => "Vibrance — boosts muted colors while protecting skin tones",
        "Saturation" => "Saturation — boosts all colors' intensity equally",
        "Dehaze" => "Dehaze — cuts atmospheric haze and adds local contrast",
        "Radius X" => "Radius X — adjusts the horizontal radius as a fraction of the frame width",
        "Radius Y" => "Radius Y — adjusts the vertical radius as a fraction of the frame height",
        "Gradient width" => "Gradient width — adjusts the transition between the two outer lines in normalized frame units",
        "Mask angle" => "Mask angle — rotates the gradient around the center in degrees",
        "Grade Hue" => "Grade Hue — tint color for the selected tonal band's wheel",
        "Grade Saturation" => {
            "Grade Saturation — tint strength for the selected band; 0 disables the wheel"
        }
        "Grade Luminance" => {
            "Grade Luminance — brightens or darkens the selected tonal band"
        }
        "Blending" => "Blending — how much the shadow/midtone/highlight bands overlap",
        "Balance" => "Balance — shifts the crossovers; positive gives highlights more reach",
        "Local Sharpness" => {
            "Local Sharpness — adds extra edge sharpening within the masked area"
        }
        "Local Noise" => "Local Noise — denoises the masked area independently of the global Detail panel",
        "Amount" => "Amount — sharpening strength",
        "Radius" => "Radius — size of the sharpened edge detail",
        "Detail" => "Detail — how strongly sharpening affects fine texture vs. edges",
        "Masking" => "Masking — limits sharpening to edges, protecting flat areas",
        "AI Amount" => "AI Amount — blends the cached machine-learning denoise plate into the photo",
        "Opacity" => "Opacity — overall strength multiplier for this mask's adjustments",
        "Color" => "Color — reduces colored speckle; 25 matches the automatic default. Best judged at 100% zoom.",
        "Color Detail" => "Color Detail — keeps fine color edges distinct. Higher values can leave more speckles.",
        "Color Smoothness" => "Color Smoothness — smooths larger patches of uneven color. Higher values can soften subtle color changes.",
        "Luminance" => "Luminance — smooths brightness grain; 0 preserves original detail. Best judged at 100% zoom.",
        "Luminance Detail" => "Luminance Detail — keeps fine texture as you reduce noise. Higher values can leave more grain.",
        "Luminance Contrast" => "Luminance Contrast — preserves broader changes in brightness. Higher values can leave uneven patches.",
        "Size" => "Size — brush diameter",
        "Feather" => "Feather — softness of the brush or mask edge",
        "Flow" => "Flow — how much effect each stroke pass applies",
        "Density" => "Density — maximum strength a stroke can build up to",
        "Low" => "Low — lower bound of the range mask",
        "High" => "High — upper bound of the range mask",
        "Range feather" => "Range feather — softness at the range mask's edge",
        _ => return None,
    })
}

pub(crate) fn color_grading_controls(
    ui: &mut egui::Ui,
    grade: &mut ColorGrade,
    band: &mut GradeBand,
    fine: bool,
) -> bool {
    let bands = [
        (GradeBand::Shadows, "Shadows"),
        (GradeBand::Midtones, "Midtones"),
        (GradeBand::Highlights, "Highlights"),
        (GradeBand::Global, "Global"),
    ];
    if crate::v2::enabled(ui.ctx()) {
        if let Some(next) = crate::v2::segment(ui, ui.id().with("grade"), *band, &bands) {
            *band = next;
        }
    } else {
        ui.horizontal(|ui| {
            for (candidate, label) in bands {
                ui.selectable_value(band, candidate, label);
            }
        });
    }

    let mut changed = false;
    let wheel = match band {
        GradeBand::Shadows => &mut grade.shadows,
        GradeBand::Midtones => &mut grade.midtones,
        GradeBand::Highlights => &mut grade.highlights,
        GradeBand::Global => &mut grade.global,
    };
    ui.vertical_centered(|ui| {
        let size = ui.available_width().clamp(80.0, 140.0);
        changed |= color_wheel(
            ui,
            "grade_color_wheel",
            &mut wheel.hue,
            &mut wheel.sat,
            size,
        )
        .changed();
    });
    changed |= slider(ui, "Grade Hue", &mut wheel.hue, 0.0..=360.0, 0.0, fine);
    changed |= slider(
        ui,
        "Grade Saturation",
        &mut wheel.sat,
        0.0..=100.0,
        0.0,
        fine,
    );
    changed |= slider(
        ui,
        "Grade Luminance",
        &mut wheel.luma,
        -100.0..=100.0,
        0.0,
        fine,
    );
    changed |= slider(ui, "Blending", &mut grade.blending, 0.0..=100.0, 50.0, fine);
    changed |= slider(ui, "Balance", &mut grade.balance, -100.0..=100.0, 0.0, fine);
    changed
}

/// A develop adjustment slider with three ergonomic extras over a bare
/// [`egui::Slider`]: **double-click resets** to `default`, holding Shift (`fine`)
/// slows the drag for precise tweaks, and positive values carry an explicit `+`
/// sign. Returns whether `value` changed.
pub(crate) fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
) -> bool {
    slider_with_response(ui, label, value, range, default, fine).0
}

/// The calibrated As Shot label may lie beyond the adjustment range.
/// Preserve that value on display and when switching to Custom.
pub(crate) fn wb_slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
) -> bool {
    // Keep the existing Shift-drag anchor behavior for in-range values.
    let clamping = if range.contains(value) {
        egui::SliderClamping::Always
    } else {
        egui::SliderClamping::Edits
    };
    slider_with_clamping(ui, label, value, range, default, fine, clamping).0
}

/// Offer the same guidance when tabbing through the noise controls.
pub(crate) fn noise_tuning_slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    default: f32,
    fine: bool,
) -> bool {
    let (changed, rail) = slider_with_response(ui, label, value, 0.0..=100.0, default, fine);
    if rail.has_focus() && !rail.hovered() && !rail.dragged() {
        if let Some(desc) = slider_description(label) {
            rail.show_tooltip_text(help_text(desc));
        }
    }
    changed
}

/// [`slider`], additionally handing back the rail's [`egui::Response`] — for
/// callers that key behavior off the interaction itself (e.g. the Masking
/// slider's held-modifier mask overlay).
pub(crate) fn slider_with_response(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
) -> (bool, egui::Response) {
    slider_with_clamping(
        ui,
        label,
        value,
        range,
        default,
        fine,
        egui::SliderClamping::Always,
    )
}

fn slider_with_clamping(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    fine: bool,
    clamping: egui::SliderClamping,
) -> (bool, egui::Response) {
    let before = *value;
    let (lo, hi) = (*range.start() as f64, *range.end() as f64);
    // Bipolar sliders (those that can go negative, e.g. ±100 adjustments) show an
    // explicit '+' on positives; unipolar ones (e.g. Temp in Kelvin) don't.
    let signed = lo < 0.0;
    // Wide unipolar ranges (only Temp today) get a log mapping, like
    // Lightroom's temperature control — linear would cram 2000–8000K, where
    // photos actually live, into the first sliver of travel.
    let logarithmic = !signed && lo > 0.0 && hi / lo >= 10.0;
    // Per-slider key for the drag anchor we stash across frames.
    let anchor_id = ui.id().with(label);
    let mut anchor: Option<(f64, f64)> = ui.memory(|m| m.data.get_temp(anchor_id));

    // Drive the value through get/set so the handle and the numeric readout (both
    // painted from `get`) reflect the value live. The stock `Slider` maps the
    // cursor's absolute position straight to the value; in fine mode that made the
    // display track the cursor 1:1 and snap back to the scaled value only on
    // release. Instead we anchor at the drag's start `(cursor_value, real_value)`
    // and advance the real value by a scaled fraction of the cursor's travel since.
    // That's a pure function of the *current* cursor position, so it stays correct
    // even when egui re-runs a frame (a sizing pass would otherwise double-apply a
    // relative delta). Coarse drags keep the absolute mapping, incl. click-to-jump.
    let float = crate::v2_develop::slider_start(ui);
    let slider = egui::Slider::from_get_set(lo..=hi, |set| {
        if let Some(new_abs) = set {
            *value = if fine {
                let (a0, v0) = *anchor.get_or_insert((new_abs, *value as f64));
                fine_adjust(v0 as f32, (new_abs - a0) as f32, &range)
            } else {
                (new_abs as f32).clamp(lo as f32, hi as f32)
            };
        }
        *value as f64
    })
    .clamping(clamping)
    .logarithmic(logarithmic)
    .custom_formatter(move |n, decimals| {
        // Match egui's default formatting, but on bipolar sliders show an
        // explicit '+' on positives (it already shows '-' on negatives).
        let s = egui::emath::format_with_decimals_in_range(n, decimals);
        if signed && !s.starts_with('-') && s.bytes().any(|b| b.is_ascii_digit() && b != b'0') {
            format!("+{s}")
        } else {
            s
        }
    });
    let resp = if float.is_some() || crate::v2::enabled(ui.ctx()) {
        crate::v2_develop::adjustment_row(ui, label, slider)
    } else {
        ui.add(slider.text(label))
    };
    crate::v2_develop::slider_end(ui, float, &resp);
    let resp = match slider_description(label) {
        Some(desc) => resp.on_hover_text(help_text(desc)),
        None => resp,
    };

    // Hold the anchor for the duration of the press; drop it on release so the
    // next drag re-anchors.
    if fine && resp.is_pointer_button_down_on() {
        if let Some(a) = anchor {
            ui.memory_mut(|m| m.data.insert_temp(anchor_id, a));
        }
    } else {
        ui.memory_mut(|m| m.data.remove::<(f64, f64)>(anchor_id));
    }

    let mut changed = *value != before;
    // The slider rail doesn't reliably surface double-clicks through `ui.add`;
    // re-interact for click sensing so double-click-to-reset works.
    if resp.interact(egui::Sense::click()).double_clicked() {
        *value = default;
        changed = true;
    }
    if changed {
        crate::cull_toast::action(ui.ctx(), || {
            let number = format!("{value:.2}");
            format!(
                "Set {label} to {}",
                number.trim_end_matches('0').trim_end_matches('.')
            )
        });
    }
    (changed, resp)
}

/// Fine-adjustment step: advance the drag's anchor value by a scaled fraction of
/// how far the cursor has travelled (in value units) since the anchor was set.
/// Result is clamped to `range`.
pub(crate) fn fine_adjust(
    anchor: f32,
    cursor_travel: f32,
    range: &std::ops::RangeInclusive<f32>,
) -> f32 {
    (anchor + cursor_travel * FINE_ADJUST_SCALE).clamp(*range.start(), *range.end())
}
pub(crate) fn help_text(desc: &str) -> String {
    let body = desc.split_once(" — ").map_or(desc, |(_, b)| b);
    let first = body.split_whitespace().next().unwrap_or("");
    if first.ends_with('s')
        && !matches!(
            first,
            "shadows" | "highlights" | "brightness" | "pixels" | "blacks" | "whites"
        )
    {
        let mut chars = body.chars();
        format!(
            "{}{}",
            chars.next().unwrap_or_default().to_uppercase(),
            chars.as_str()
        )
    } else {
        format!("Controls {body}")
    }
}
