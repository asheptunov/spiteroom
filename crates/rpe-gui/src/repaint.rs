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
        "{} — Spiteroom",
        path.file_stem().unwrap_or_default().to_string_lossy()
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
    // that finds a job finished needs one more to show it.
    let was_busy = busy(app);
    app.pump_import();
    app.pump_deletion();
    crate::copy_flow::pump(app);
    if let Some(outcome) = app.export_flow.exporter.poll() {
        app.status = outcome.summary();
    }
    app.pump_update_check();
    app.pump_update_install(ctx);
    app.pump_subject_select();
    if gallery {
        cull_toast::finish_frame(app, ctx);
    }
    crate::input_owner::finish_frame(app, ctx);
    if was_busy || busy(app) {
        ctx.request_repaint();
    }
}

fn busy(app: &RpeApp) -> bool {
    app.export_flow.exporter.is_busy()
        || app.import_flow.importer.is_busy()
        || app.overlays.copy.is_busy()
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
        let app = RpeApp::new(catalog);
        let ctx = egui::Context::default();
        let mut titles = || {
            let output = frame(&ctx, |ui| sync_title(&app, ui.ctx()));
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            commands
                .iter()
                .filter(|c| matches!(c, egui::ViewportCommand::Title(_)))
                .count()
        };
        assert_eq!(titles(), 1);
        assert_eq!(titles(), 0);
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
