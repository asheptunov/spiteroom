//! When a frame asks for another one. An idle app must not (#529), and a
//! finished background job must still reach the screen.

use super::*;

/// Sends the title only when it changes: every viewport command asks for another
/// frame, so sending it each frame kept an idle app painting.
pub(crate) fn sync_title(app: &RpeApp, ctx: &egui::Context) {
    let Some(path) = app.session.catalog.path() else {
        return;
    };
    let title = format!(
        "{} — {}",
        path.file_stem().unwrap_or_default().to_string_lossy(),
        crate::branding::APP_NAME
    );
    let id = egui::Id::new("window title");
    if ctx.data(|d| d.get_temp::<String>(id)).as_ref() == Some(&title) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, title.clone()));
    ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
}

/// Collect background results at the end of a frame.
pub(crate) fn pump(app: &mut RpeApp, ctx: &egui::Context, gallery: bool) {
    // A result collected here arrives after the frame was drawn, so the frame
    // that finds a job finished needs one more to show it. Some are collected by
    // a dialog earlier in the frame, so what was busy a frame ago counts too.
    let last = egui::Id::new("busy last frame");
    let was_busy = busy(app) || ctx.data(|d| d.get_temp::<bool>(last)) == Some(true);
    app.pump_import();
    app.pump_deletion();
    crate::app_library::relink_job::pump(app, ctx);
    crate::copy_flow::pump(app);
    crate::rename_flow::pump(app);
    if let Some(outcome) = app.export_flow.exporter.poll() {
        export_destination::finished(app, &outcome);
        crate::overlays::notices::export_finished(app, ctx, &outcome);
    }
    app.pump_update_check();
    app.pump_update_install(ctx);
    app.pump_subject_select();
    crate::transfer::ai::pump(app, ctx);
    if gallery {
        cull_toast::finish_frame(app, ctx);
    }
    crate::thumbs::presence::pump(app, ctx);
    let news = crate::overlays::notices::track(app, ctx);
    crate::input_owner::finish_frame(app, ctx);
    crate::v2_focus::finish_frame(ctx);
    if crate::ui_denoise_queue::current(app).is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let now_busy = busy(app);
    ctx.data_mut(|d| d.insert_temp(last, now_busy));
    // Cells queue their thumbnails as they are drawn, after this frame's dispatch.
    let undispatched = app.thumbs.take_undispatched();
    if was_busy || now_busy || undispatched || news && gallery {
        ctx.request_repaint();
    }
}

fn busy(app: &RpeApp) -> bool {
    app.export_flow.exporter.is_busy()
        || app.import_flow.importer.is_busy()
        || app.overlays.using_originals()
        || app.overlays.moving_originals()
        || app.update_flow.checker.is_busy()
        || app.update_flow.installer.is_busy()
        || app.subject.is_busy()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_with_photos;
    use std::time::Duration;

    fn frame(ctx: &egui::Context, run: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        ctx.run_ui(Default::default(), run)
    }

    fn delay(output: &egui::FullOutput) -> Duration {
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    #[test]
    fn an_unchanged_title_is_not_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = rpe_catalog::Catalog::open(dir.path().join("Work.rpedb")).unwrap();
        let mut app = RpeApp::new(catalog);
        let ctx = egui::Context::default();
        let titles = |app: &RpeApp| {
            let output = frame(&ctx, |ui| sync_title(app, ui.ctx()));
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            commands
                .iter()
                .filter(|c| matches!(c, egui::ViewportCommand::Title(_)))
                .count()
        };
        assert_eq!(titles(&app), 1);
        assert_eq!(titles(&app), 0);
        app.session.catalog = rpe_catalog::Catalog::open(dir.path().join("Travel.rpedb")).unwrap();
        assert_eq!(titles(&app), 1);
    }

    /// Pump until nothing asks for another frame.
    fn settle(app: &mut RpeApp, ctx: &egui::Context) {
        for _ in 0..4 {
            frame(ctx, |ui| pump(app, ui.ctx(), false));
        }
    }

    #[test]
    fn a_disk_deletion_is_collected_and_shown_without_input() {
        let (mut app, _) = app_with_photos(1);
        let ctx = egui::Context::default();
        settle(&mut app, &ctx);
        let results = app.overlays.deletion.hand_driven(&[]);
        let pumped = |app: &mut RpeApp| delay(&frame(&ctx, |ui| pump(app, ui.ctx(), false)));
        assert_eq!(pumped(&mut app), Duration::ZERO, "a running deletion");
        // The worker dies without a result or a request for a frame.
        drop(results);
        assert_eq!(
            pumped(&mut app),
            Duration::ZERO,
            "the outcome is not drawn yet"
        );
        assert!(app.status.contains("Could not finish deleting"));
        for _ in 0..3 {
            pumped(&mut app);
        }
        assert_eq!(pumped(&mut app), Duration::MAX);
    }

    #[test]
    fn a_burst_clean_up_collected_by_its_dialog_still_gets_a_frame() {
        let (mut app, _) = app_with_photos(1);
        let ctx = egui::Context::default();
        settle(&mut app, &ctx);
        let results = app.overlays.bursts.hand_driven();
        frame(&ctx, |ui| pump(&mut app, ui.ctx(), false));
        // egui's own follow-ups for that frame are spent before the worker ends.
        for _ in 0..3 {
            frame(&ctx, |_| {});
        }
        results.send(Default::default()).unwrap();
        // The dialog code polls it before the pump, as in `RpeApp::ui`.
        let output = frame(&ctx, |ui| {
            crate::ui_originals::bursts(&mut app, ui.ctx());
            pump(&mut app, ui.ctx(), false);
        });
        assert!(!app.overlays.bursts.is_busy());
        assert_eq!(delay(&output), Duration::ZERO);
    }

    #[test]
    fn a_newly_wanted_thumbnail_gets_the_frame_that_dispatches_it() {
        let (mut app, _) = app_with_photos(1);
        let ctx = egui::Context::default();
        settle(&mut app, &ctx);
        let key = crate::thumbs::ThumbKey::Path("new.arw".into());
        app.thumbs.lookup(key.clone(), true);
        let mut pumped = || delay(&frame(&ctx, |ui| pump(&mut app, ui.ctx(), false)));
        assert_eq!(pumped(), Duration::ZERO);
        for _ in 0..3 {
            pumped();
        }
        assert_eq!(pumped(), Duration::MAX, "asking once is enough");
    }

    #[test]
    fn a_finished_export_gets_one_more_frame_then_the_app_sleeps() {
        let (mut app, _) = app_with_photos(1);
        let (exporter, results) = crate::export::hand_driven();
        app.export_flow.exporter = exporter;
        let ctx = egui::Context::default();
        let mut pumped = || delay(&frame(&ctx, |ui| pump(&mut app, ui.ctx(), false)));
        pumped();
        results
            .send(crate::export::ExportMsg::Finished(Default::default()))
            .unwrap();
        assert_eq!(pumped(), Duration::ZERO, "the result is not drawn yet");
        // egui paints a follow-up frame or two of its own.
        for _ in 0..3 {
            pumped();
        }
        assert_eq!(pumped(), Duration::MAX);
    }
}
