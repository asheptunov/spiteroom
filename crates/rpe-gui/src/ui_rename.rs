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
        let fresh = self.focus;
        // One line, so that a long name does not push the field out of view.
        ui.add(egui::Label::new(format!("Current name: {current}")).truncate());
        let label = ui.label("New name");
        let mut submitted = false;
        ui.horizontal(|ui| {
            let edit = if v2::enabled(ui.ctx()) {
                v2::field(ui, &mut self.text)
            } else {
                egui::TextEdit::singleline(&mut self.text)
            };
            let mut out = edit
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
            let typed = format!("{}.x", self.text.trim());
            ui.add_space(4.);
            let shown = ui
                .colored_label(
                    ui.visuals().error_fg_color,
                    explain(problem, [self.path.as_path(), Path::new(&typed)]),
                )
                .on_hover_text(problem.to_string());
            if fresh {
                shown.scroll_to_me(None);
            }
        }
        submitted
    }
}

/// The problem with the middle of long names left out, so that the reason stays
/// in view.
fn explain<'a>(problem: &Problem, paths: impl IntoIterator<Item = &'a Path>) -> String {
    let mut text = problem.to_string();
    for path in paths {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let letters: Vec<char> = stem.chars().collect();
        if letters.len() > 34 {
            let start: String = letters[..18].iter().collect();
            let end: String = letters[letters.len() - 14..].iter().collect();
            text = text.replace(
                &*stem,
                &format!("{}…{}", start.trim_end(), end.trim_start()),
            );
        }
    }
    text
}

/// Show the open dialog, if any.
pub(crate) fn show(app: &mut RpeApp, ctx: &Context) {
    crate::copy_flow::show_problems(app, ctx);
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
    let blocked = rename_flow::blocked(app);
    let pending = &app.overlays.rename.pending;
    let closed = modal(
        ctx,
        "Unfinished rename",
        |ui| {
            ui.label("Spiteroom could not finish renaming these files. It tries again each time you open this catalog.");
            ui.label("Select “Stop trying” to leave the files with the names they have now.");
            if let Some(reason) = &blocked {
                ui.label(reason);
            }
            for item in pending {
                ui.add_space(6.);
                let paths = item.files.iter().flat_map(|(a, b)| [a.as_path(), b]);
                ui.strong(explain(&item.problem, paths))
                    .on_hover_text(item.problem.to_string());
                let name = |p: &Path| p.file_name().unwrap_or_default().display().to_string();
                for (from, to) in &item.files {
                    ui.label(format!("Old name: {}", name(from)));
                    ui.label(format!("New name: {}", name(to)));
                }
                if let Some(folder) = item.files.first().and_then(|(from, _)| from.parent()) {
                    ui.label(format!("Folder: {}", folder.display()));
                }
            }
        },
        |ui| {
            let again = egui::Button::new("Try again");
            retry = ui.add_enabled(blocked.is_none(), again).clicked();
            stop = ui.button("Stop trying").clicked();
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

/// A dialog with its actions below the scrolling content. In a window too short
/// for both, the actions scroll too. Returns whether the user closed it.
pub(crate) fn modal(
    ctx: &Context,
    title: &str,
    body: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
) -> bool {
    let bounds = ctx.content_rect();
    let small = bounds.width() < 340. || bounds.height() < 300.;
    let tiny = bounds.height() < 190.;
    let margin = if small { 10 } else { 18 };
    let mut frame = egui::Frame::window(&ctx.global_style()).inner_margin(margin);
    if v2::enabled(ctx) {
        frame = frame.corner_radius(22).fill(v2::glass_color(ctx, 247));
    }
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new(("rename", title)))
        .frame(frame)
        .show(ctx, |ui| {
            let edges = 2. * f32::from(margin) + if small { 8. } else { 28. };
            ui.set_width((bounds.width() - edges).clamp(80., 420.));
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = v2::icon(ui, "Close", "close").clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(title).heading()).truncate());
                    });
                });
            });
            ui.add_space(8.);
            let around = match (tiny, small) {
                (true, _) => 75.,
                (_, true) => 130.,
                _ => 165.,
            };
            let mut actions = Some(actions);
            egui::ScrollArea::vertical()
                .max_height((bounds.height() - around).max(30.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    body(ui);
                    if let Some(actions) = actions.take_if(|_| tiny) {
                        ui.add_space(12.);
                        ui.horizontal_wrapped(actions);
                    }
                });
            if let Some(actions) = actions {
                ui.add_space(12.);
                ui.horizontal_wrapped(actions);
            }
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| v2::enabled(ctx)) {
        let mut shapes = Vec::new();
        crate::v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    close || modal.should_close()
}
