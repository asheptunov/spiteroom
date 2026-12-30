//! Version and snapshot thumbnail widgets.
use super::*;

pub(crate) fn show(ui: &mut Ui, app: &RpeApp, index: usize, snapshot: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(58., 42.), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let Some(asset) = app.develop.working_id.and_then(|id| app.asset(id)) else {
        return response;
    };
    let (salt, recipe, label) = if snapshot {
        let s = &app.develop.develop_snapshots[index];
        (Id::new((s.id, &s.created_at)), &s.develop, &s.name)
    } else {
        let v = &app.develop.develop_versions[index];
        (
            Id::new(v.id),
            // The list is not refreshed by edits to the selected version.
            if Some(v.id) == app.develop.working_version {
                &asset.develop
            } else {
                &v.develop
            },
            &v.name,
        )
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Preview {label}"))
    });
    let revision = Id::new((
        app.develop.working_id,
        app.develop.working_version,
        app.develop.develop_history.first().map(|h| h.id),
    ));
    // Returning to a previous version after a different version was edited
    // must refresh the now-inactive version's thumbnail too.
    let epoch = ui.ctx().data_mut(|d| {
        let cursor =
            d.get_temp_mut_or_insert_with(Id::new("versions revision"), || (revision, 0_u64));
        if cursor.0 != revision {
            *cursor = (revision, cursor.1.wrapping_add(1));
        }
        cursor.1
    });
    let catalog = app.session.catalog.path();
    let frame = asset.frame_index as usize;
    let key = Id::new((
        epoch,
        match recipe.profile {
            Profile::Dcp(id) => Some((
                id,
                (recipe.dcp_camera_tone, recipe.v2_minor),
                recipe.dcp_highlights,
                recipe.dcp_camera_boundary,
                recipe.dcp_preserve_hue,
            )),
            _ => None,
        },
        catalog,
        &asset.path,
        snapshot,
        salt,
        revision,
    ));
    let thumb = request(ui, key, catalog, &asset.path, recipe, frame, VERSIONS, true);
    let unavailable = matches!(thumb, Some(None));
    // Keep the full hit area but fit both outlines to the visible image.
    let rect = if let Some(Some(tex)) = thumb {
        let size = tex.size_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let fit = egui::Rect::from_center_size(rect.center(), size * scale);
        egui::Image::new(SizedTexture::new(tex.id(), fit.size()))
            .corner_radius(4)
            .paint_at(ui, fit);
        fit
    } else {
        ui.painter()
            .rect_filled(rect, 5, egui::Color32::from_black_alpha(65));
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if unavailable { "!" } else { "…" },
            egui::FontId::proportional(14.),
            ui.visuals().weak_text_color(),
        );
        rect
    };
    let glow = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
        if crate::v2::motion(ui.ctx()) {
            0.12
        } else {
            0.
        },
    );
    ui.painter().rect_stroke(
        rect.expand(1.),
        5,
        (1.5, ui.visuals().strong_text_color().gamma_multiply(glow)),
        egui::StrokeKind::Inside,
    );
    let response =
        egui::Response { rect, ..response }.on_hover_cursor(egui::CursorIcon::PointingHand);
    if unavailable {
        response
            .on_hover_text("Preview unavailable. Open this version to check the photo and profile.")
    } else {
        response
    }
}
