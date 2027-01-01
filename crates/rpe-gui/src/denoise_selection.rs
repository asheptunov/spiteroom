//! Apply one undoable edit per selected version. Keep already enabled edits intact.
use crate::{denoise_queue::Owner, develop_preview, DevelopAction, RpeApp};
use rpe_catalog::AssetId;
use rpe_core::DevelopSettings;

pub(crate) fn button(app: &mut RpeApp, ui: &mut egui::Ui) -> bool {
    let ids = app.cull_targets();
    action(app, ui, &ids, "Denoise selected photos")
}

pub(crate) fn menu_button(app: &mut RpeApp, ui: &mut egui::Ui, ids: &[AssetId]) {
    if ids.len() >= 2 && action(app, ui, ids, &format!("Denoise {} photos", ids.len())) {
        ui.close();
    }
}

fn action(app: &mut RpeApp, ui: &mut egui::Ui, ids: &[AssetId], label: &str) -> bool {
    if ids.len() < 2 {
        return false;
    }
    let help = "Enable AI Denoise on each selected photo. Edits are saved. Completed results are saved locally when space allows.";
    if !ui.button(label).on_hover_text(help).clicked() {
        return false;
    }
    if !rpe_ai::denoise_store::present(&crate::app_paths::denoise_models_dir()) {
        app.status =
            "Open Detail in Develop and enable Denoise to download the model first.".into();
    } else {
        start(app, ids, |app, owner, settings| {
            let preview = app.preview_state.preview();
            let Some(queue) = develop_preview::background(preview) else {
                return false;
            };
            let gate = develop_preview::denoise_gate(preview);
            gate.plates
                .select(queue.session(), &owner.path, owner.frame);
            queue.submit(owner, settings, gate, Some(None)).is_some()
        });
    }
    true
}

pub(crate) fn warnings(app: &mut RpeApp) {
    let gate = develop_preview::denoise_gate(app.preview_state.preview());
    gate.plates.disk.observe(
        &app.session.catalog,
        app.settings_flow.settings.denoise_unused_gib,
    );
    if let Some(message) =
        develop_preview::background(app.preview_state.preview()).and_then(|q| q.take_warning())
    {
        app.status = message;
    }
}

fn start(
    app: &mut RpeApp,
    ids: &[AssetId],
    mut submit: impl FnMut(&RpeApp, Owner, &DevelopSettings) -> bool,
) {
    let mut count = 0;
    for &id in ids {
        let Some((owner, settings)) = enable(app, id) else {
            continue;
        };
        if submit(app, owner, &settings) {
            count += 1;
        }
    }
    app.status = if count == ids.len() {
        format!("AI Denoise enabled for {count} photos.")
    } else {
        format!(
            "AI Denoise started for {count} of {} photos. Check the remaining photos in Develop.",
            ids.len()
        )
    };
}

fn enable(app: &mut RpeApp, id: AssetId) -> Option<(Owner, DevelopSettings)> {
    let asset = app.asset(id)?;
    let live = app.develop.working_id == Some(id);
    let version = if live {
        app.develop.working_version?
    } else {
        asset.versions.active_version_id
    };
    let owner = Owner {
        id,
        version,
        path: asset.path.clone(),
        frame: asset.frame_index,
        catalog: app.session.catalog.path().map(ToOwned::to_owned),
    };
    let mut settings = app.export_settings_for(id)?;
    if !settings.ai_denoise.enabled {
        let default = app.settings_flow.settings.ai_denoise_amount.clamp(1., 100.);
        crate::ui_develop_sliders::denoise::turn_on(&mut settings, default);
        if live {
            app.commit_edit();
            *app.develop.working_mut() = settings.clone();
            app.stage_working(DevelopAction::Auto);
            app.commit_edit();
            if app.develop.history.settled != settings {
                return None;
            }
        } else {
            app.session
                .catalog
                .commit_develop(version, &settings, DevelopAction::Auto)
                .ok()?;
            app.asset_mut(id)?.develop = settings.clone();
        }
    }
    settings.ai_denoise.requested().then_some((owner, settings))
}

#[cfg(feature = "stress-harness")]
#[path = "denoise_selection_stress.rs"]
mod measurement;

/// Native worker and opt-in measurement must run before GUI or logging setup.
pub(crate) fn handle_command() -> bool {
    if let Some(result) = rpe_ai::denoise_worker::entry() {
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return true;
    }
    #[cfg(feature = "stress-harness")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--measure-denoise-selection")
    {
        measurement::run();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denoise_selection_requires_multiple_targets_and_an_installed_model() {
        use egui_kittest::{kittest::Queryable, Harness};
        for gallery in [false, true] {
            let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
            app.session.select(ids.clone());
            let mut h = Harness::new_ui_state(
                |ui, app: &mut RpeApp| {
                    button(app, ui);
                },
                app,
            );
            crate::v2::enable(&h.ctx, gallery);
            h.run();
            let action = h.get_by_label("Denoise selected photos");
            if gallery {
                action.focus();
                h.run();
                h.key_press(egui::Key::Enter);
            } else {
                action.click();
            }
            h.run();
            assert!(h.state().status.contains("download the model"));
            assert!(!h.state().develop.working().ai_denoise.enabled);
            h.state_mut().session.select_single(ids[0]);
            h.run();
            assert!(h.query_by_label("Denoise selected photos").is_none());
        }
    }
    #[test]
    fn photo_context_menu_counts_the_selection_only_on_a_selected_photo() {
        use egui_kittest::{kittest::Queryable, Harness};
        for gallery in [false, true] {
            let (mut app, ids) = crate::smoke_helpers::app_with_photos(4);
            app.session.select(ids[..3].iter().copied());
            let mut h = Harness::new_ui_state(
                move |ui, (app, target): &mut (RpeApp, AssetId)| {
                    crate::v2::enable(ui.ctx(), gallery);
                    app.thumb_context_menu(ui, *target);
                },
                (app, ids[1]),
            );
            h.run_steps(4);
            h.get_by_label("Denoise 3 photos");

            h.state_mut().1 = ids[3];
            h.run_steps(4);
            assert!(h.query_by_label("Denoise 3 photos").is_none());
            h.get_by_label("Rename photo…");
        }
    }

    #[test]
    fn denoise_selection_keeps_the_amount_of_a_v2_0_edit() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(2);
        let mut old = app.export_settings_for(ids[1]).unwrap();
        old.process_version = rpe_core::ProcessVersion::V2;
        old.v2_minor = rpe_core::V2Minor::V2_0;
        old.ai_denoise.amount = 65.;
        let version = app.asset(ids[1]).unwrap().versions.active_version_id;
        app.session
            .catalog
            .commit_develop(version, &old, DevelopAction::Auto)
            .unwrap();
        app.reload_assets();
        app.settings_flow.settings.ai_denoise_amount = 45.;
        let mut amounts = vec![];
        start(&mut app, &ids, |_, _, settings| {
            amounts.push((settings.v2_minor, settings.ai_denoise.amount));
            true
        });
        assert_eq!(amounts[0].1, 45.);
        assert_eq!(amounts[1], (rpe_core::V2Minor::V2_0, 65.));
    }
    #[test]
    fn denoise_overlapping_selections_preserve_order_existing_amounts_and_edits() {
        let (mut app, ids) = crate::smoke_helpers::app_with_photos(4);
        let mut saved = app.export_settings_for(ids[1]).unwrap();
        saved.exposure = 1.25;
        rpe_core::develop::set_ai_denoise(&mut saved, true);
        saved.ai_denoise.set_amount(74.);
        let version = app.asset(ids[1]).unwrap().versions.active_version_id;
        app.session
            .catalog
            .commit_develop(version, &saved, DevelopAction::Auto)
            .unwrap();
        app.reload_assets();
        app.settings_flow.settings.ai_denoise_amount = 45.;
        let mut queued = vec![];
        for selection in [&ids[..3], &ids[1..]] {
            start(&mut app, selection, |_, owner, settings| {
                queued.push(owner.id);
                if owner.id == ids[1] {
                    assert_eq!(settings, &saved);
                } else {
                    assert_eq!(settings.ai_denoise.amount, 45.);
                }
                true
            });
        }
        assert_eq!(queued, [&ids[..3], &ids[1..]].concat());
        for &id in &ids {
            assert_eq!(
                app.export_settings_for(id).unwrap(),
                app.session
                    .catalog
                    .active_develop_version(id)
                    .unwrap()
                    .develop
            );
        }
    }
}
