//! The window title names the open catalog.

use std::path::Path;

/// Sends the title only when it changes: every viewport command asks for another
/// frame, so sending it each frame kept an idle app painting (#529).
pub(crate) fn sync(ctx: &egui::Context, catalog: Option<&Path>) {
    let Some(path) = catalog else {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn titles_sent(ctx: &egui::Context, catalog: &str) -> usize {
        let output = ctx.run_ui(Default::default(), |ui| {
            sync(ui.ctx(), Some(Path::new(catalog)));
        });
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter(|c| matches!(c, egui::ViewportCommand::Title(_)))
            .count()
    }

    #[test]
    fn an_unchanged_title_is_not_sent_again() {
        let ctx = egui::Context::default();
        assert_eq!(titles_sent(&ctx, "Work.rpedb"), 1);
        assert_eq!(titles_sent(&ctx, "Work.rpedb"), 0);
        assert_eq!(titles_sent(&ctx, "Travel.rpedb"), 1);
    }
}
