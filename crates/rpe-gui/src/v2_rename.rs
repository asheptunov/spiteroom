use super::*;
#[derive(Clone, Default)]
struct Draft {
    asset: AssetId,
    src: std::path::PathBuf,
    text: String,
    focus: bool,
    error: String,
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
        error: String::new(),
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

pub(super) fn editor(app: &mut RpeApp, ui: &mut Ui) -> bool {
    let Some(mut draft) = ui.data_mut(|d| d.remove_temp::<Draft>(key())) else {
        return false;
    };
    if app.asset(draft.asset).is_none_or(|a| a.path != draft.src) {
        return false;
    }
    let mut out = egui::TextEdit::singleline(&mut draft.text)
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
        match rpe_catalog::rename::photo(&app.session.catalog, &draft.src, &draft.text) {
            Ok(_) => {
                app.reload_assets();
                return true;
            }
            Err(e) => {
                app.reload_assets();
                app.status = e.clone();
                draft.error = e;
                draft.focus = true;
            }
        }
    }
    if !draft.error.is_empty() {
        r.response.on_hover_text(&draft.error);
    }
    ui.data_mut(|d| d.insert_temp(key(), draft));
    true
}
