use super::*;
pub(super) fn paint(
    ui: &mut Ui,
    thumbs: &mut ThumbStore,
    (i, c): (usize, &rpe_catalog::ScanCandidate),
    checked: bool,
    (selected, cursor): (bool, bool),
    size: egui::Vec2,
) -> (Response, Response) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let name = c.path.file_name().unwrap_or_default().to_string_lossy();
    let enabled = !c.already_imported;
    // Named by file, so keyboard focus stays with it as rows scroll. Photos
    // already in the catalog are passed over.
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(rect, Id::new(("import tile", i)), sense);
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            enabled,
            selected,
            if enabled {
                format!("Highlight {name}")
            } else {
                format!("{name}. Skipped because this exact path is already in the catalog.")
            },
        )
    });
    let duplicate_reason = "Skipped because this exact path is already in the catalog.";
    let ink = ui.visuals().strong_text_color();
    let p = ui.painter_at(rect);
    let image = Rect::from_min_max(rect.min + vec2(7., 7.), rect.max - vec2(7., 33.));
    let (tex, pending) = thumbs.lookup(ThumbKey::Path(c.path.clone()), ui.is_rect_visible(rect));
    let fitted = Rect::from_center_size(
        image.center(),
        tex.as_ref().map_or(image.size(), |t| {
            crate::v2_library::grid_keys::image_size(t.size_vec2(), image.size())
        }),
    );
    let center = fitted.right_top() + vec2(-13., 13.);
    let check = ui.interact(
        Rect::from_center_size(center, vec2(34., 34.)),
        r.id.with("check"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    check.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, checked, name.as_ref())
    });
    let duration = if v2::motion(ui.ctx()) { 0.14 } else { 0. };
    let blend = |salt, on| {
        ui.ctx()
            .animate_bool_with_time(r.id.with(salt), on, duration)
    };
    let hover = blend("hover", r.hovered() || check.hovered());
    // Virtualized cells may return after many frames. Don't resume an
    // offscreen selection animation with its stale starting value.
    let frame = ui.ctx().cumulative_pass_nr();
    let last = ui.data_mut(|d| {
        let id = r.id.with("last drawn");
        let old = d.get_temp::<u64>(id);
        d.insert_temp(id, frame);
        old
    });
    let edge = ui.ctx().animate_bool_with_time(
        r.id.with("edge"),
        selected,
        if last == frame.checked_sub(1) {
            duration
        } else {
            0.
        },
    );
    // As in the gallery: highlighted is filled, the cursor is an outline.
    let ringed = cursor || r.has_focus();
    crate::v2_library::cursor::marks(ui, rect, edge, hover, ringed);
    let bright = blend("checked", checked);
    if let Some(tex) = tex {
        let dest = Rect::from_center_size(
            fitted.center(),
            fitted.size() * (1. + hover * 0.025 - edge * 0.016),
        );
        p.image(
            tex.id(),
            dest,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE.gamma_multiply(0.33 + 0.67 * bright),
        );
    } else {
        p.text(
            image.center(),
            egui::Align2::CENTER_CENTER,
            if pending { "…" } else { "No preview" },
            egui::FontId::proportional(13.),
            ink,
        );
    }
    let label = if enabled {
        name.as_ref()
    } else {
        "Already in catalog"
    };
    let galley = p.layout_job(egui::text::LayoutJob::simple_singleline(
        truncate(label, 20),
        egui::FontId::proportional(13.),
        ink,
    ));
    p.galley(
        rect.center_bottom() - vec2(galley.size().x / 2., 25.),
        galley,
        ink,
    );
    let box_rect = Rect::from_center_size(center, vec2(21., 21.));
    p.rect_filled(box_rect, 5, Color32::from_black_alpha(180));
    p.rect_stroke(
        box_rect,
        5,
        Stroke::new(
            if check.has_focus() || check.hovered() {
                2.5
            } else {
                1.3
            },
            Color32::WHITE,
        ),
        StrokeKind::Inside,
    );
    if checked {
        p.add(egui::Shape::line(
            vec![
                center + vec2(-5., 0.),
                center + vec2(-1., 4.),
                center + vec2(6., -4.),
            ],
            (2., Color32::WHITE),
        ));
    }
    (
        r.on_hover_text(if enabled {
            name.into_owned()
        } else {
            format!("{name}\n{duplicate_reason}")
        }),
        check.on_hover_text(if enabled {
            "Include this photo or the highlighted group"
        } else {
            duplicate_reason
        }),
    )
}
