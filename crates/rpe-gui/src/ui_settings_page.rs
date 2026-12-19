//! Full-window surfaces for Import and Settings. Separate areas keep
//! returning to the workspace independent of the current document and zoom.
use super::*;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};

pub(crate) fn page(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let bounds = ctx.content_rect();
    let mut back = false;
    let popup = egui::Popup::is_any_open(ctx);
    egui::Area::new(Id::new(("gallery page", title)))
        .order(egui::Order::Middle)
        .fixed_pos(bounds.min)
        .constrain(false)
        .fade_in(false)
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            ui.set_min_size(bounds.size());
            ui.set_max_size(bounds.size());
            let light = v2::light(ctx);
            ui.painter().rect_filled(
                bounds,
                0,
                if light {
                    Color32::from_rgb(230, 230, 228)
                } else {
                    Color32::from_rgb(33, 33, 35)
                },
            );
            let margin = if bounds.width() < 620. { 12. } else { 24. };
            let mut page =
                ui.new_child(UiBuilder::new().max_rect(bounds.shrink2(vec2(margin, 14.))));
            page.horizontal(|ui| {
                back = v2::icon(ui, "Back", "prev").clicked();
                ui.heading(title);
            });
            page.add_space(14.);
            body(&mut page);
        });
    // Escape belongs to the innermost dialog, then the current page.
    let mouse_back = ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
    let close = back
        || (!popup
            && !ctx.any_popup_open()
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && (mouse_back
                || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))));
    if close {
        ctx.data_mut(|d| d.insert_temp(Id::new("return screen"), title == "Settings"));
    }
    close
}

pub(super) fn sections(ui: &mut Ui, tab: &mut SettingsTab) -> Ui {
    let rows = [
        (SettingsTab::Interface, "Interface"),
        (SettingsTab::Catalog, "Catalog"),
        (SettingsTab::Keybindings, "Keyboard"),
        (SettingsTab::Updates, "Updates"),
        (SettingsTab::Developer, "Developer"),
    ];
    let rect = ui.available_rect_before_wrap();
    let mut body = rect;
    if rect.width() < 600. {
        ui.horizontal_wrapped(|ui| {
            for (id, name) in rows {
                ui.selectable_value(tab, id, name);
            }
        });
        body.min.y = ui.cursor().top() + 10.;
    } else {
        let width = (rect.width() * 0.2).clamp(145., 220.);
        let mut rail = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(rect.min, vec2(width, rect.height()))),
        );
        rail.spacing_mut().interact_size = vec2(width - 16., 40.);
        egui::ScrollArea::vertical()
            .id_salt("settings sections")
            .show(&mut rail, |ui| {
                for (id, name) in rows {
                    ui.selectable_value(tab, id, name);
                    if *tab == id {
                        subnav(ui, id);
                    }
                }
            });
        body.min.x += width + 24.;
    }
    let mut view = ui.new_child(UiBuilder::new().max_rect(body));
    view.set_clip_rect(body.intersect(ui.clip_rect()));
    view
}

pub(super) fn clipping(ui: &mut Ui, flash: &mut bool) {
    v2::toggle(ui, flash, "Flash Develop clipping overlay")
        .on_hover_text("Pulse the warning for clipped highlights and shadows.");
}

pub(super) fn action(ui: &mut Ui, enabled: bool, name: &str) -> bool {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled(enabled, egui::Button::new(name)).clicked()
        })
        .inner
    })
    .inner
}

pub(super) fn crash_reports(
    ui: &mut Ui,
    recovery: &mut crate::panic_recovery::PanicRecoveryFlow,
    error: &mut Option<String>,
) {
    ui.add_space(18.);
    heading(ui, "Crash reports");
    let path = crate::app_paths::logs_dir();
    ui.weak(path.display().to_string());
    if action(ui, true, "Open crash report folder") {
        if let Err(e) = std::fs::create_dir_all(&path).and_then(|()| open::that(&path)) {
            *error = Some(format!("Could not open crash report folder. {e}"));
        }
    }
    let ready = recovery.can_review();
    if action(ui, ready, "Review crash reports…") {
        recovery.review_next();
    }
    if !ready {
        ui.weak("No crash reports awaiting review.");
    }
}

pub(super) fn keyboard(ui: &mut Ui, overlay: &mut SettingsOverlay, binding_width: f32) {
    let gallery = v2::enabled(ui.ctx());
    let scroll_height = if gallery {
        ui.available_height()
    } else {
        (ui.available_height() - 78.0).max(180.0)
    };
    egui::ScrollArea::both()
        .max_height(scroll_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for context in overlay.contexts() {
                ui.add_space(4.0);
                let heading = if gallery {
                    heading(ui, context)
                } else {
                    ui.heading(context)
                };
                ui.separator();
                // The pinned heading covers the grid. Clip its hit targets too.
                let clip = ui.clip_rect();
                if gallery && heading.rect.top() < clip.top() {
                    let mut body = clip;
                    body.min.y += heading.rect.height() + 17.;
                    ui.set_clip_rect(body);
                }
                egui::Grid::new(format!("settings_keybindings_{context}"))
                    .num_columns(5)
                    .striped(true)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("Action");
                        ui.strong("Binding");
                        ui.strong("Alternate");
                        ui.strong("Default");
                        ui.strong("Id");
                        ui.end_row();

                        let mut i = 0;
                        while i < overlay.rows.len() {
                            if overlay.rows[i].context != context || overlay.rows[i].is_alternate {
                                i += 1;
                                continue;
                            }

                            let alt_idx = overlay.rows.iter().enumerate().skip(i + 1).find_map(
                                |(idx, row)| {
                                    (row.context == context
                                        && row.action == overlay.rows[i].action
                                        && row.is_alternate)
                                        .then_some(idx)
                                },
                            );

                            if let Some(alt_idx) = alt_idx {
                                let (left, right) = overlay.rows.split_at_mut(alt_idx);
                                let primary = &mut left[i];
                                let alternate = &mut right[0];
                                ui.label(&primary.action);
                                settings_binding_cell(ui, primary, binding_width);
                                settings_binding_cell(ui, alternate, binding_width);
                                ui.monospace(crate::widgets_misc::display_chord(
                                    &primary.default_chord,
                                ));
                                ui.monospace(&primary.id);
                                ui.end_row();
                            } else {
                                let row = &mut overlay.rows[i];
                                ui.label(&row.action);
                                settings_binding_cell(ui, row, binding_width);
                                ui.label("");
                                ui.monospace(crate::widgets_misc::display_chord(
                                    &row.default_chord,
                                ));
                                ui.monospace(&row.id);
                                ui.end_row();
                            }

                            i += 1;
                        }
                    });
                if gallery {
                    ui.set_clip_rect(clip);
                    let top = ui.clip_rect().top();
                    let h = heading.rect.height() + 17.;
                    let y = top.min(ui.cursor().top() - h);
                    if y > heading.rect.top() {
                        let bar = Rect::from_min_size(
                            egui::pos2(ui.clip_rect().left(), y),
                            vec2(ui.clip_rect().width(), h),
                        );
                        let p = ui.painter();
                        p.rect_filled(
                            bar,
                            0,
                            if v2::light(ui.ctx()) {
                                Color32::from_rgb(230, 230, 228)
                            } else {
                                Color32::from_rgb(33, 33, 35)
                            },
                        );
                        crate::v2::header_edge(ui, bar);
                        p.text(
                            bar.left_center() + vec2(4., 0.),
                            egui::Align2::LEFT_CENTER,
                            context,
                            egui::TextStyle::Heading.resolve(ui.style()),
                            ui.visuals().strong_text_color(),
                        );
                    }
                }
            }
        });
}
#[derive(Clone, Default)]
struct Outline {
    tab: u8,
    names: Vec<String>,
    active: usize,
}
fn outline() -> Id {
    Id::new("settings outline")
}
pub(super) fn begin(ui: &Ui, tab: SettingsTab) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            outline(),
            Outline {
                tab: tab as u8,
                ..Default::default()
            },
        )
    });
}
pub(crate) fn heading(ui: &mut Ui, name: &str) -> egui::Response {
    let h = ui.heading(name);
    let visible = h.rect.top() <= ui.clip_rect().top() + 8.;
    let jump = ui.ctx().data_mut(|d| {
        let o = d.get_temp_mut_or_default::<Outline>(outline());
        if visible {
            o.active = o.names.len();
        }
        o.names.push(name.to_string());
        d.remove_temp::<bool>(outline().with(name)).unwrap_or(false)
    });
    if jump {
        h.scroll_to_me(Some(egui::Align::TOP));
    }
    h
}
fn subnav(ui: &mut Ui, tab: SettingsTab) {
    let Some(o) = ui.ctx().data(|d| d.get_temp::<Outline>(outline())) else {
        return;
    };
    if o.tab != tab as u8 || o.names.len() < 2 {
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = vec2(24., 31.);
        ui.spacing_mut().item_spacing.y = 0.;
        for (i, name) in o.names.iter().enumerate() {
            let active = i == o.active;
            let r = ui
                .horizontal(|ui| {
                    ui.add_space(20.);
                    let text = egui::RichText::new(name);
                    if ui
                        .add(
                            egui::Button::new(if active { text.strong() } else { text.weak() })
                                .frame(false),
                        )
                        .clicked()
                    {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(outline().with(name), true));
                    }
                })
                .response
                .rect;
            let color = if active {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color().gamma_multiply(0.45)
            };
            ui.painter().vline(
                r.left() + 10.,
                r.y_range(),
                (if active { 3. } else { 1. }, color),
            );
        }
    });
}
