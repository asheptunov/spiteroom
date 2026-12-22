//! The rename dialog and the notice about unfinished renames.
use crate::{rename_flow, v2, RpeApp};
use egui::{Context, Ui};
use rpe_catalog::rename::{Options, Problem};
use std::path::{Path, PathBuf};

pub struct Dialog {
    path: PathBuf,
    pub(crate) text: String,
    pub(crate) problem: Option<Problem>,
    /// Select the text when the dialog opens.
    focus: bool,
}

impl Dialog {
    pub(crate) fn new(path: &Path) -> Self {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        Self {
            path: path.into(),
            text: stem.into_owned(),
            problem: None,
            focus: true,
        }
    }

    /// Returns whether Enter was pressed in the field.
    fn fields(&mut self, ui: &mut Ui) -> bool {
        let current = self.path.file_name().unwrap_or_default().to_string_lossy();
        ui.label(format!("Current name: {current}"));
        let label = ui.label("New name");
        let mut submitted = false;
        ui.horizontal(|ui| {
            let mut out = egui::TextEdit::singleline(&mut self.text)
                .id(ui.id().with("new photo name"))
                .desired_width((ui.available_width() - 64.).max(80.))
                .show(ui);
            if let Some(extension) = self.path.extension() {
                ui.label(format!(".{}", extension.to_string_lossy()));
            }
            let field = out.response.response.clone().labelled_by(label.id);
            submitted = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if std::mem::take(&mut self.focus) {
                field.request_focus();
                use egui::text::{CCursor, CCursorRange};
                let all =
                    CCursorRange::two(CCursor::new(0), CCursor::new(self.text.chars().count()));
                out.state.cursor.set_char_range(Some(all));
                out.state.store(ui.ctx(), field.id);
            }
        });
        if let Some(problem) = &self.problem {
            ui.add_space(4.);
            ui.colored_label(ui.visuals().error_fg_color, problem.to_string());
        }
        submitted
    }
}

/// Show the open dialog, if any.
pub(crate) fn show(app: &mut RpeApp, ctx: &Context) {
    if app.overlays.rename.is_busy() {
        return;
    }
    if let Some(dialog) = app.overlays.rename.dialog.take() {
        rename(app, ctx, dialog);
    } else if !app.overlays.rename.pending.is_empty() {
        unfinished(app, ctx);
    }
}

fn rename(app: &mut RpeApp, ctx: &Context, mut dialog: Dialog) {
    let changed = matches!(dialog.problem, Some(Problem::ChangedSinceImport(_)));
    let (mut submit, mut anyway, mut cancel) = (false, false, false);
    let mut entered = false;
    let closed = modal(
        ctx,
        "Rename photo",
        |ui| entered = dialog.fields(ui),
        |ui| {
            submit = ui.button("Rename").clicked();
            if changed {
                anyway = ui.button("Rename anyway").clicked();
            }
            cancel = ui.button("Cancel").clicked();
        },
    );
    if cancel || closed && !entered {
        return;
    }
    if submit || anyway || entered {
        let options = Options {
            allow_changed: anyway,
        };
        match rename_flow::submit(app, &dialog.path, &dialog.text, options) {
            Ok(()) => return,
            Err(problem) => {
                dialog.problem = Some(problem);
                dialog.focus = true;
            }
        }
    }
    app.overlays.rename.dialog = Some(dialog);
}

fn unfinished(app: &mut RpeApp, ctx: &Context) {
    let (mut retry, mut stop) = (false, false);
    let pending = &app.overlays.rename.pending;
    let closed = modal(
        ctx,
        "Unfinished rename",
        |ui| {
            ui.label("Spiteroom could not finish renaming these files.");
            for item in pending {
                ui.add_space(6.);
                ui.strong(item.problem.to_string());
                for (from, to) in &item.files {
                    let new = to.file_name().unwrap_or_default().to_string_lossy();
                    ui.label(format!("{} → {new}", from.display()));
                }
            }
            ui.add_space(6.);
            ui.label("Spiteroom tries again each time you open this catalog.");
        },
        |ui| {
            retry = ui.button("Try again").clicked();
            stop = ui
                .button("Stop trying")
                .on_hover_text("Leave the files with the names they have now.")
                .clicked();
        },
    );
    if retry {
        rename_flow::retry(app);
    } else if stop {
        rename_flow::dismiss(app);
    } else if closed {
        app.overlays.rename.pending.clear();
    }
}

/// A dialog with its actions below the scrolling content. Returns whether the
/// user closed it.
fn modal(
    ctx: &Context,
    title: &str,
    body: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
) -> bool {
    let mut frame = egui::Frame::window(&ctx.global_style()).inner_margin(18);
    if v2::enabled(ctx) {
        frame = frame.corner_radius(22).fill(v2::glass_color(ctx, 247));
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new(("rename", title)))
        .frame(frame)
        .show(ctx, |ui| {
            let bounds = ctx.content_rect();
            ui.set_width((bounds.width() - 64.).clamp(180., 420.));
            ui.horizontal(|ui| {
                ui.heading(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = v2::icon(ui, "Close", "close").clicked();
                });
            });
            ui.add_space(8.);
            egui::ScrollArea::vertical()
                .max_height((bounds.height() - 165.).max(65.))
                .auto_shrink([false, true])
                .show(ui, body);
            ui.add_space(12.);
            ui.horizontal_wrapped(actions);
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| v2::enabled(ctx)) {
        let mut shapes = Vec::new();
        crate::v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    close || modal.should_close()
}
