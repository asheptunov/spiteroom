//! One progress stack independent of the lens that started the work.
use crate::{
    denoise_preview::{self, DenoiseStatus},
    develop_preview::{queue_denoise, DenoiseAction},
    ui_develop_sliders::denoise,
    v2, RpeApp,
};
use egui::{Context, Ui};

pub(crate) fn mask_menu(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        const HELP: &str = concat!(
            env!("RPE_BRAND_DISPLAY_NAME"),
            " downloads a model on first use to select areas of your photo on this computer."
        );
        if v2::enabled(ui.ctx()) {
            ui.menu_button("AI Select", body);
            v2::info(ui, HELP);
        } else {
            v2::help(ui.menu_button("AI Select ⏷", body).response, HELP);
        }
    });
}

fn task(ui: &mut Ui, label: &str, progress: Option<(usize, usize)>, unit: &str) {
    if let Some((done, total)) = progress.filter(|&(_, total)| total > 0) {
        ui.label(label);
        denoise_preview::progress(ui, done as u64, total as u64, unit, 1.);
    } else {
        busy_label(ui, label);
    }
}

fn busy_label(ui: &mut Ui, label: &str) {
    ui.weak(format!("{}…", label.trim_end_matches(['.', '…'])));
}

pub(crate) fn selection_model(ui: &mut Ui, phase: &str, progress: Option<(u64, u64)>) {
    if let Some((done, total)) = progress.filter(|&(_, total)| total > 0) {
        ui.label("Downloading selection model");
        denoise_preview::progress(ui, done, total, "MB", 1_000_000.);
    } else {
        busy_label(ui, phase);
    }
}

pub(crate) fn show(app: &mut RpeApp, ctx: &Context) {
    crate::denoise_selection::warnings(app);
    let import = app.import_flow.importer.progress();
    let export = app.export_flow.exporter.is_busy();
    let mask = app.subject.status();
    let copy = app.overlays.copy.progress();
    let relinking = app.catalog_flow.relink.is_some();
    let deleting = app.overlays.deletion.is_busy();
    let rename = app.overlays.rename.progress(ctx.input(|i| i.time));
    let status = if denoise_preview::requested(app.develop.working()) {
        denoise::status(app)
    } else {
        DenoiseStatus::Off
    };
    let current = crate::ui_denoise_queue::current(app);
    let ai = current.is_some() || denoise_preview::running(&status);
    let key = egui::Id::new("compact import progress");
    if import.is_none() {
        ctx.data_mut(|d| d.remove::<bool>(key));
    }
    let mini = ctx.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
    let t = ctx.animate_bool_with_time(key, mini, if v2::motion(ctx) { 0.18 } else { 0. });
    let quiet = !ai
        && !export
        && mask.is_none()
        && copy.is_none()
        && rename.is_none()
        && !deleting
        && !relinking;
    crate::overlays::notices::show(app, ctx);
    if quiet && import.is_none() {
        return;
    }
    let top = crate::overlays::notices::below(ctx, 74., &["update_toast"]);
    egui::Area::new("background work".into())
        .anchor(egui::Align2::RIGHT_TOP, [-20., top])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(if mini && quiet && t >= 1. { 6 } else { 12 })
                .corner_radius(v2::rounding(ctx, if mini && quiet { 24 } else { 16 }))
                .fill(v2::glass_color(ctx, 241))
                .show(ui, |ui| {
                    let width = (ctx.content_rect().width() - 70.).clamp(120., 360.);
                    let gallery = v2::enabled(ctx);
                    let alone = import.is_some() && quiet && gallery;
                    ui.set_width(if alone {
                        egui::lerp(width..=36., t)
                    } else {
                        width
                    });
                    if let Some(phase) = mask {
                        ui.push_id("selection", |ui| {
                            selection_model(ui, &phase, app.subject.download_progress());
                        });
                    }
                    if let Some((job, waiting)) = &current {
                        crate::ui_denoise_queue::show(app, ui, job, *waiting);
                    } else if ai {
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
                                queue_denoise(app, DenoiseAction::Cancel);
                                rpe_core::develop::set_ai_denoise(app.develop.working_mut(), false);
                                app.stage_working(crate::DevelopAction::Auto);
                            }
                        });
                    }
                    if let Some((done, total)) = import {
                        ui.push_id("import", |ui| {
                            let draw = |ui: &mut Ui| {
                                ui.horizontal(|ui| {
                                    if v2::icon(ui, "Minimize import", "minus").clicked() {
                                        ui.data_mut(|d| d.insert_temp(key, true));
                                    }
                                    ui.label("Importing photos");
                                });
                                denoise_preview::progress(
                                    ui,
                                    done as u64,
                                    total as u64,
                                    "photos",
                                    1.,
                                );
                                if ui.button("Cancel import").clicked() {
                                    app.import_flow.importer.cancel();
                                }
                            };
                            if t >= 1. || mini && !alone {
                                let r = v2::icon(ui, "Show import progress", "plus");
                                let f = (done as f32 / total.max(1) as f32).clamp(0., 1.);
                                let points = (0..=64)
                                    .map(|i| {
                                        r.rect.center()
                                            + egui::Vec2::angled(
                                                std::f32::consts::TAU * (f * i as f32 / 64. - 0.25),
                                            ) * 18.
                                    })
                                    .collect();
                                if gallery {
                                    ui.painter().add(egui::Shape::line(
                                        points,
                                        (2., ui.visuals().selection.stroke.color),
                                    ));
                                }
                                if r.on_hover_text(format!("{done} of {total} photos"))
                                    .clicked()
                                {
                                    ui.data_mut(|d| d.insert_temp(key, false));
                                }
                            } else if t > 0. && alone {
                                let h = egui::lerp(130.0..=36., t);
                                let rect = egui::Rect::from_min_size(
                                    ui.cursor().min,
                                    egui::vec2(width, h),
                                );
                                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                                child.set_clip_rect(ui.clip_rect().intersect(
                                    rect.with_max_x(rect.left() + ui.available_width()),
                                ));
                                child.multiply_opacity(1. - t);
                                draw(&mut child);
                                ui.add_space(h);
                            } else {
                                draw(ui);
                            }
                        });
                    }
                    if copy.is_some() {
                        ui.push_id("copy", |ui| {
                            let job = &app.overlays.copy;
                            task(ui, job.label(), copy, "files");
                            if !job.is_cancelling() && ui.button("Cancel copy").clicked() {
                                job.cancel();
                            }
                        });
                    }
                    if let Some((done, total)) = rename {
                        ui.push_id("rename", |ui| {
                            let (label, count) = crate::rename_flow::task((done, total));
                            let moving = app.overlays.rename.moving();
                            let label = if moving { "Moving originals" } else { label };
                            task(ui, label, count, "photos");
                            if total > 1
                                && ui
                                    .button(if moving {
                                        "Cancel move"
                                    } else {
                                        "Cancel rename"
                                    })
                                    .clicked()
                            {
                                app.overlays.rename.cancel();
                            }
                        });
                    }
                    if let Some(job) = &app.catalog_flow.relink {
                        ui.push_id("relink discovery", |ui| {
                            task(
                                ui,
                                if job.canceled() {
                                    "Canceling search…"
                                } else {
                                    "Searching for missing originals…"
                                },
                                None,
                                "",
                            );
                            if !job.canceled() && crate::mouse_click::button(ui, "Cancel search") {
                                job.cancel();
                            }
                        });
                    }
                    if deleting {
                        ui.push_id("disk deletion", |ui| {
                            task(
                                ui,
                                if cfg!(windows) {
                                    "Moving photos to the Recycle Bin"
                                } else {
                                    "Moving photos to Trash"
                                },
                                app.overlays.deletion.progress(),
                                "files",
                            );
                        });
                    }
                    if export {
                        let label = app.export_flow.exporter.phase_label().map_or_else(
                            || "Exporting".into(),
                            |phase| format!("Exporting — {phase}"),
                        );
                        ui.push_id("export", |ui| {
                            task(ui, &label, app.export_flow.exporter.progress(), "%");
                            if app.export_flow.exporter.can_cancel()
                                && crate::tasks::cancel_button(ui, "Cancel export")
                            {
                                app.export_flow.exporter.cancel();
                            }
                        });
                    }
                });
        });
}

#[test]
fn export_progress_is_a_percentage() {
    use egui_kittest::{kittest::Queryable, Harness};
    let h = Harness::new_ui(|ui| task(ui, "Exporting", Some((29, 100)), "%"));
    h.get_by_label("29%");
}

#[test]
fn first_use_notice_is_shared() {
    for target in crate::subject_select::AiTarget::GALLERY {
        assert!(!target.tooltip().contains("download"));
    }
}

#[test]
fn model_progress_shows_a_bar_for_known_totals_and_a_compact_label_otherwise() {
    use egui_kittest::{kittest::Queryable, Harness};
    let h = Harness::new_ui(|ui| {
        selection_model(ui, "Downloading…", Some((25_000_000, 100_000_000)));
        selection_model(ui, "Preparing…", Some((0, 0)));
    });
    h.get_by_label("25 / 100 MB");
    h.get_by_label("Preparing…");
}
