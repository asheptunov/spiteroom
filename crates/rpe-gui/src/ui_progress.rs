//! One progress stack independent of the lens that started the work.
use crate::{
    denoise_preview::{self, DenoiseStatus},
    ui_develop_sliders::denoise,
    v2, RpeApp,
};
use egui::{Context, Ui};

pub(crate) fn info(ui: &mut Ui, text: &str) {
    let response = v2::icon(ui, text, "info");
    if response.clicked() || response.has_focus() {
        response.show_tooltip_text(text);
    }
}

pub(crate) fn mask_info(ui: &mut Ui) {
    info(
        ui,
        "Spiteroom downloads each selection model on first use. Your photos stay on this computer.",
    );
}

fn task(ui: &mut Ui, label: &str, progress: Option<(usize, usize)>, unit: &str) {
    ui.label(label);
    if let Some((done, total)) = progress {
        denoise_preview::progress(ui, done as u64, total as u64, unit, 1.);
    } else {
        ui.spinner();
    }
}

pub(crate) fn show(app: &mut RpeApp, ctx: &Context) {
    let import = app.import_flow.importer.progress();
    let export = app.export_flow.exporter.is_busy();
    let mask = app.subject.status();
    let status = if denoise_preview::requested(app.develop.working()) {
        denoise::status(app)
    } else {
        DenoiseStatus::Off
    };
    let ai = denoise_preview::running(&status);
    if !ai && mask.is_none() && import.is_none() && !export {
        return;
    }
    egui::Area::new("background work".into())
        .anchor(egui::Align2::RIGHT_TOP, [-20., 74.])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(12)
                .corner_radius(16)
                .fill(v2::glass_color(ctx, 241))
                .show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 70.).clamp(120., 240.));
                    if let Some(phase) = mask {
                        ui.push_id("selection", |ui| {
                            if let Some((done, total)) = app.subject.download_progress() {
                                ui.label("Downloading selection model");
                                denoise_preview::progress(ui, done, total, "MB", 1_000_000.);
                            } else {
                                task(ui, &phase, None, "");
                            }
                        });
                    }
                    if ai {
                        ui.push_id("noise reduction", |ui| {
                            let downloading = matches!(status, DenoiseStatus::Downloading { .. });
                            ui.label(if downloading {
                                "Downloading AI noise reduction"
                            } else {
                                "AI noise reduction"
                            });
                            denoise_preview::controls(ui, &status);
                            if ui
                                .button(if downloading {
                                    "Cancel download"
                                } else {
                                    "Cancel denoise"
                                })
                                .clicked()
                            {
                                app.preview_state.preview_mut().cancel_denoise();
                                app.develop.working_mut().ai_denoise.enabled = false;
                                app.stage_working(crate::DevelopAction::Auto);
                            }
                        });
                    }
                    if import.is_some() {
                        ui.push_id("import", |ui| {
                            task(ui, "Importing photos", import, "photos");
                            if ui.button("Cancel import").clicked() {
                                app.import_flow.importer.cancel();
                            }
                        });
                    }
                    if export {
                        let label = app.export_flow.exporter.phase_label().map_or_else(
                            || "Exporting".into(),
                            |phase| format!("Exporting — {phase}"),
                        );
                        ui.push_id("export", |ui| {
                            task(ui, &label, app.export_flow.exporter.progress(), "")
                        });
                    }
                });
        });
}

#[test]
fn first_use_notice_is_shared() {
    for target in crate::subject_select::AiTarget::GALLERY {
        assert!(!target.tooltip().contains("download"));
    }
}
