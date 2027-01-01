//! Full-window surfaces for Import and Settings. Separate areas keep
//! returning to the workspace independent of the current document and zoom.
use super::*;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};

pub(crate) fn page(ctx: &egui::Context, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    page_with_action(ctx, title, |_| {}, body)
}

pub(crate) fn page_with_action(
    ctx: &egui::Context,
    title: &str,
    action: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) -> bool {
    let bounds = ctx.content_rect();
    let mut back = false;
    let popup = egui::Popup::is_any_open(ctx);
    let shown = egui::Area::new(Id::new(("gallery page", title == "Settings")))
        .order(egui::Order::Middle)
        .fixed_pos(bounds.min)
        .constrain(false)
        .fade_in(false)
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            ui.set_min_size(bounds.size());
            ui.set_max_size(bounds.size());
            let light = v2::light(ctx);
            let bg = if light {
                Color32::from_rgb(230, 230, 228)
            } else {
                Color32::from_rgb(33, 33, 35)
            };
            ui.painter().rect_filled(bounds, 0, bg);
            {
                let t = if v2::motion(ctx) {
                    ctx.animate_bool_with_time(Id::new("settings veil"), true, 0.2)
                } else {
                    1.
                };
                if let Some(shape) = crate::v2_glass::frost::backdrop(ctx, bounds, 0, 1. - 0.87 * t)
                {
                    ui.painter().add(shape);
                }
                ui.set_opacity(t);
            }
            let left = bounds.left_top() + vec2(24., 21.);
            let mut nav = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(left + vec2(10., 3.), vec2(32., 32.))),
            );
            back = v2::icon(&mut nav, "Back", "prev").clicked();
            let mut row = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(left, vec2(bounds.width() - 48., 38.)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let action_bounds = Rect::from_min_max(
                egui::pos2((bounds.right() - 110.).max(left.x), left.y),
                bounds.right_top() + vec2(-24., 59.),
            );
            let mut actions = ui.new_child(
                UiBuilder::new()
                    .max_rect(action_bounds)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            action(&mut actions);
            row.add_space(86.);
            row.label(egui::RichText::new(title).heading().strong());
            let mut content = bounds.shrink2(vec2(24., 14.));
            content.min.y = left.y + 52.;
            let mut page = ui.new_child(UiBuilder::new().max_rect(content));
            body(&mut page);
        });
    // Settings is modal over toasts and notices. Import has lenses of its own.
    if title == "Settings" {
        crate::v2_focus::hold(&Some(shown));
    }
    // Escape belongs to the innermost dialog, then the current page.
    let mouse_back = ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
    back || (!popup
        && !ctx.any_popup_open()
        && !crate::v2_focus::foreign_modal(ctx)
        && (mouse_back
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))))
}

pub(super) fn sections(ui: &mut Ui, tab: &mut SettingsTab) -> Ui {
    let rows = [
        (SettingsTab::Interface, "Interface"),
        (SettingsTab::Performance, "Performance"),
        (SettingsTab::Catalog, "Catalog"),
        (SettingsTab::Agents, "AI agents"),
        (SettingsTab::Keybindings, "Keyboard"),
        (SettingsTab::Updates, "Updates"),
        (SettingsTab::Support, "Support"),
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
                    let open = *tab == id;
                    let t = if v2::motion(ui.ctx()) {
                        ui.ctx().animate_bool_with_time(
                            ui.id().with(("expand", id as u8)),
                            open,
                            0.16,
                        )
                    } else {
                        f32::from(open)
                    };
                    if t > 0. {
                        subnav(ui, id, t, open);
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
    heading(ui, "Logs and crash reports");
    let path = crate::app_paths::logs_dir();
    let log = crate::logging::log_file(&path);
    ui.horizontal(|ui| {
        ui.label("App log");
        if action(ui, log.exists(), "Open log") {
            if let Err(e) = open::that(&log) {
                *error = Some(format!("Could not open the log. {e}"));
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(path.display().to_string()).truncate());
        if action(ui, true, crate::ui_catalog::folder()) {
            if let Err(e) = std::fs::create_dir_all(&path).and_then(|()| open::that(&path)) {
                *error = Some(format!("Could not open crash report folder. {e}"));
            }
        }
    });
    recovery.reports(ui);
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
                                crate::widgets_misc::keycaps(
                                    ui,
                                    &primary.default_chord,
                                    binding_width,
                                    false,
                                );
                                ui.monospace(&primary.id);
                                ui.end_row();
                            } else {
                                let row = &mut overlay.rows[i];
                                ui.label(&row.action);
                                settings_binding_cell(ui, row, binding_width);
                                ui.label("");
                                crate::widgets_misc::keycaps(
                                    ui,
                                    &row.default_chord,
                                    binding_width,
                                    false,
                                );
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
    names: Vec<String>,
    active: usize,
    clicked: Option<usize>,
}
fn outline() -> Id {
    Id::new("settings outline")
}
pub(super) fn begin(ui: &Ui, tab: SettingsTab) {
    let scrolling = ui.input(|i| {
        i.raw
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
            || i.pointer.primary_down()
    });
    ui.ctx().data_mut(|d| {
        d.insert_temp(outline(), tab as u8);
        let o = d.get_temp_mut_or_default::<Outline>(outline().with(tab as u8));
        o.names.clear();
        o.active = 0;
        if scrolling {
            o.clicked = None;
        }
    });
}
pub(crate) fn heading(ui: &mut Ui, name: &str) -> egui::Response {
    let h = ui.heading(name);
    let visible = h.rect.top() <= ui.clip_rect().top() + 8.;
    let jump = ui.ctx().data_mut(|d| {
        let tab = d.get_temp::<u8>(outline()).unwrap_or_default();
        let o = d.get_temp_mut_or_default::<Outline>(outline().with(tab));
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
fn subnav(ui: &mut Ui, tab: SettingsTab, t: f32, open: bool) {
    let Some(o) = ui
        .ctx()
        .data(|d| d.get_temp::<Outline>(outline().with(tab as u8)))
    else {
        return;
    };
    if o.names.len() < 2 {
        return;
    }
    let height = o.names.len() as f32 * 31.;
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height * t), egui::Sense::hover());
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child.set_opacity(t);
    if !open {
        child.disable();
    }
    let ui = &mut child;
    ui.spacing_mut().interact_size = vec2(24., 31.);
    ui.spacing_mut().item_spacing.y = 0.;
    ui.spacing_mut().button_padding = vec2(13., 0.);
    for (i, name) in o.names.iter().enumerate() {
        let active = i == o.clicked.unwrap_or(o.active);
        let r = ui
            .horizontal(|ui| {
                ui.add_space(20.);
                let font = egui::TextStyle::Button.resolve(ui.style());
                let need = ui
                    .painter()
                    .layout_no_wrap(name.into(), font, Color32::WHITE)
                    .size()
                    .x
                    + 26.;
                let max = ui.available_width().max(24.);
                let button = egui::Button::new(name)
                    .fill(Color32::TRANSPARENT)
                    .stroke(egui::Stroke::NONE);
                let r = ui.add_sized(vec2(need.min(max), 31.), button.truncate());
                let r = if need > max { r.on_hover_text(name) } else { r };
                let lit = if v2::motion(ui.ctx()) {
                    ui.ctx()
                        .animate_bool_with_time(r.id.with("hover"), r.hovered(), 0.12)
                } else {
                    f32::from(r.hovered())
                };
                ui.painter().rect_filled(
                    r.rect,
                    16,
                    ui.visuals()
                        .text_color()
                        .gamma_multiply(0.09 * lit + if active { 0.08 } else { 0. }),
                );
                if r.clicked() {
                    ui.ctx().data_mut(|d| {
                        d.get_temp_mut_or_default::<Outline>(outline().with(tab as u8))
                            .clicked = Some(i);
                        d.insert_temp(outline().with(name), true);
                    });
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
}

pub(super) fn closed(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(Id::new("return screen"), true));
    ctx.request_repaint();
}
