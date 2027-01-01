//! One progress surface for the active job, independent of the displayed photo.
use crate::{
    denoise_preview::{self, DenoiseStatus},
    denoise_queue::Ticket,
    develop_preview, DevelopAction, RpeApp,
};

pub(crate) fn current(app: &RpeApp) -> Option<(Ticket, usize)> {
    develop_preview::background(app.preview_state.preview())?.current()
}

pub(crate) fn show(app: &mut RpeApp, ui: &mut egui::Ui, job: &Ticket, waiting: usize) {
    let name = job
        .owner()
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let status = job.status();
    let mut label = if waiting == 0 {
        format!("Denoising {name}")
    } else {
        format!("Denoising {name} · {waiting} queued")
    };
    let measured = match status {
        DenoiseStatus::Processing { total, .. } => total > 0,
        DenoiseStatus::Downloading { total, .. } => total > 0,
        _ => false,
    };
    if !crate::v2::enabled(ui.ctx()) && !measured && denoise_preview::running(&status) {
        label.push('…');
    }
    ui.push_id(
        ("denoise queue", job.owner().id, job.owner().version),
        |ui| {
            let gallery = crate::v2::enabled(ui.ctx());
            if gallery {
                ui.add(egui::Label::new(label).truncate());
            } else {
                let room = (ui.available_width() - 350.).max(70.);
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(egui::Label::new(label).truncate());
                });
            }
            if status == DenoiseStatus::Canceled {
                ui.label("Canceling denoise");
                return;
            }
            if status == DenoiseStatus::Applied || matches!(status, DenoiseStatus::Unavailable(_)) {
                return;
            }
            if gallery {
                denoise_preview::controls(ui, &status);
            } else {
                match &status {
                    DenoiseStatus::Processing {
                        completed, total, ..
                    } if *total > 0 => {
                        ui.add(
                            egui::ProgressBar::new(*completed as f32 / (*total).max(1) as f32)
                                .desired_width(145.)
                                .text(format!("{completed}/{total} tiles")),
                        );
                    }
                    DenoiseStatus::Downloading { downloaded, total } if *total > 0 => {
                        ui.add(
                            egui::ProgressBar::new(*downloaded as f32 / (*total).max(1) as f32)
                                .desired_width(145.)
                                .show_percentage(),
                        );
                    }
                    _ => {}
                }
            }
            let caption = if matches!(status, DenoiseStatus::Downloading { .. }) {
                "Cancel download"
            } else {
                "Cancel denoise"
            };
            if ui
                .add(
                    egui::Button::new(caption)
                        .stroke(egui::Stroke::new(1., ui.visuals().error_fg_color)),
                )
                .clicked()
            {
                cancel(app, job);
            }
        },
    );
}

pub(crate) fn cancel(app: &mut RpeApp, job: &Ticket) {
    let owner = job.owner();
    if !develop_preview::background(app.preview_state.preview())
        .is_some_and(|queue| queue.cancel_current(job))
    {
        return;
    }
    if Some(owner.id) == app.develop.working_id
        && Some(owner.version) == app.develop.working_version
    {
        rpe_core::develop::set_ai_denoise(app.develop.working_mut(), false);
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        return;
    }
    // The photographer may be editing a different version of this photo.
    // Read the latest saved edit so that cancellation changes only AI.
    let Ok(versions) = app.session.catalog.develop_versions(owner.id) else {
        app.status = "Denoise canceled. Could not read the saved edit.".into();
        return;
    };
    let Some(mut version) = versions.into_iter().find(|v| v.id == owner.version) else {
        return;
    };
    rpe_core::develop::set_ai_denoise(&mut version.develop, false);
    if app
        .session
        .catalog
        .commit_develop(owner.version, &version.develop, DevelopAction::Auto)
        .is_err()
    {
        app.status = "Denoise canceled. Could not save the change to the photo.".into();
        return;
    }
    if let Some(asset) = app.asset_mut(owner.id) {
        if asset.versions.active_version_id == owner.version {
            asset.develop = version.develop.clone();
        }
    }
    if Some(owner.id) == app.develop.working_id {
        if let Some(v) = app
            .develop
            .develop_versions
            .iter_mut()
            .find(|v| v.id == owner.version)
        {
            *v = version;
        }
    }
    app.status = "Denoise canceled.".into();
}
