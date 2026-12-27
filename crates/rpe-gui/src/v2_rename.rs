use super::*;
#[derive(Clone, Default)]
struct Draft {
    asset: AssetId,
    src: std::path::PathBuf,
    text: String,
    focus: bool,
}
fn key() -> Id {
    Id::new("rename source photo")
}
pub(crate) fn start(app: &RpeApp, ctx: &egui::Context, id: AssetId) {
    let Some(a) = app.asset(id) else { return };
    let draft = Draft {
        asset: id,
        src: a.path.clone(),
        text: a
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        focus: true,
    };
    ctx.data_mut(|d| d.insert_temp(key(), draft));
    ctx.request_repaint();
}
pub(crate) fn cancel(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<Draft>(key()).is_some())
}
pub(crate) fn open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Draft>(key()).is_some())
}

/// Below this width the floating lens buttons cover the header field.
const HEADER_FIELD_MIN_WIDTH: f32 = 900.;

/// The filename field in the workspace header. The dialog takes over where the
/// field does not fit, and when a name needs an explanation.
pub(super) fn editor(app: &mut RpeApp, ui: &mut Ui) -> bool {
    let Some(mut draft) = ui.data_mut(|d| d.remove_temp::<Draft>(key())) else {
        return false;
    };
    if app.asset(draft.asset).is_none_or(|a| a.path != draft.src) {
        return false;
    }
    if ui.ctx().content_rect().width() < HEADER_FIELD_MIN_WIDTH {
        app.overlays.rename.explain(&draft.src, draft.text, None);
        return false;
    }
    // No box to inset from: this one is a heading with a line under it.
    #[expect(clippy::disallowed_methods, reason = "a field without a frame")]
    let field = egui::TextEdit::singleline(&mut draft.text);
    let mut out = field
        .font(egui::TextStyle::Heading)
        .id(key().with("field"))
        .frame(egui::Frame::NONE)
        .desired_width((ui.available_width() - 96.).clamp(70., 315.))
        .show(ui);
    let r = out.response;
    if draft.focus {
        draft.focus = false;
        r.request_focus();
        use egui::text::{CCursor, CCursorRange};
        out.state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(draft.text.chars().count()),
        )));
        out.state.store(ui.ctx(), r.id);
    }
    ui.painter().hline(
        r.rect.x_range(),
        r.rect.bottom(),
        (1., ui.visuals().text_color()),
    );
    let save = icon(ui, "Save filename", "check").clicked()
        || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
    if icon(ui, "Cancel rename", "close").clicked() {
        return true;
    }
    if save {
        let result = crate::rename_flow::submit(app, &draft.src, &draft.text, Default::default());
        if let Err(problem) = result {
            app.overlays
                .rename
                .explain(&draft.src, draft.text, Some(problem));
        }
        return true;
    }
    ui.data_mut(|d| d.insert_temp(key(), draft));
    true
}
