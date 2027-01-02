use super::{compare, cull, review, CatalogPhoto, EmptyApp};
use crate::catalog_session;
use eframe::egui::{self, vec2};
use rpe_catalog::{AssetId, PhotoSummary};

pub enum Inspection {
    Compare(compare::Compare),
    Review(review::Review),
}

impl EmptyApp {
    pub(super) fn selected_order(&self) -> Vec<AssetId> {
        self.assets
            .iter()
            .filter(|photo| self.selection.contains(&photo.id))
            .map(|photo| photo.id)
            .collect()
    }

    pub(super) fn start_compare(&mut self) {
        if let Ok(ids) = self.selected_order().try_into() {
            self.inspection = Some(Inspection::Compare(compare::Compare::new(ids)));
            self.inspection_thumbs.reset();
        }
    }

    pub(super) fn start_review(&mut self) {
        let ids = if self.selection.active() {
            self.selected_order()
        } else {
            self.assets.iter().map(|photo| photo.id).collect()
        };
        self.inspection = review::Review::new(ids).map(Inspection::Review);
        self.inspection_thumbs.reset();
    }

    pub(super) fn show_inspection(&mut self, ui: &mut egui::Ui) {
        let Some(mut inspection) = self.inspection.take() else {
            return;
        };
        let wanted = match &inspection {
            Inspection::Compare(compare) => compare.ids.to_vec(),
            Inspection::Review(review) => vec![review.current()],
        };
        let catalog = self.catalog.as_deref();
        let registry = &self.registry;
        let photos = wanted
            .iter()
            .map(|id| {
                catalog
                    .and_then(|catalog| catalog.get(*id).ok().flatten())
                    .map(|asset| PhotoSummary::from(&asset))
            })
            .collect::<Vec<_>>();
        self.thumbs.update(ui.ctx(), None, &[], |_| None);
        let request = if self.retiring.is_none() && self.thumbs.idle() {
            crate::lifecycle::request()
        } else {
            None
        };
        self.inspection_thumbs
            .update(ui.ctx(), request, &wanted, |id| {
                let photo = photos.iter().flatten().find(|photo| photo.id == id)?;
                CatalogPhoto::new(catalog?, photo.clone(), registry).ok()
            });
        let mut close = false;
        let mut edit = None;
        egui::Frame::central_panel(ui.style())
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.horizontal_wrapped(|ui| {
                    close = ui
                        .add_sized([108., 44.], egui::Button::new("‹ Photos"))
                        .clicked();
                    ui.heading(match inspection {
                        Inspection::Compare(_) => "Compare",
                        Inspection::Review(_) => "Review",
                    });
                });
                if let Some(error) = &self.error {
                    ui.label(error);
                }
                match &mut inspection {
                    Inspection::Compare(compare) => {
                        let names = [0, 1].map(|i| {
                            photos[i].as_ref().map_or_else(
                                || "Photo unavailable".to_owned(),
                                |photo| {
                                    format!(
                                        "{} · {}",
                                        if i == 0 { "A" } else { "B" },
                                        catalog_session::source_display_name(registry, photo)
                                    )
                                },
                            )
                        });
                        let textures = compare
                            .ids
                            .map(|id| self.inspection_thumbs.texture(id).cloned());
                        let unavailable =
                            compare.ids.map(|id| self.inspection_thumbs.unavailable(id));
                        edit = compare.show(ui, [&names[0], &names[1]], textures, unavailable);
                    }
                    Inspection::Review(review) => {
                        let photo = photos.first().and_then(Option::as_ref);
                        let label = photo.map_or_else(
                            || "Photo unavailable".to_owned(),
                            |photo| catalog_session::source_display_name(registry, photo),
                        );
                        let mut action = review_controls(ui, review);
                        if let Some(photo) = photo {
                            ui.label(format!(
                                "{} ★ · {} · {}",
                                photo.rating,
                                match photo.flag {
                                    rpe_catalog::Flag::Pick => "Pick",
                                    rpe_catalog::Flag::Reject => "Reject",
                                    rpe_catalog::Flag::Unflagged => "No flag",
                                },
                                cull::label_name(photo.label)
                            ));
                        }
                        ui.horizontal_wrapped(|ui| {
                            if let Some(change) = cull::controls(ui, usize::from(photo.is_some())) {
                                action = Some(review::Action::Mark(change));
                            }
                        });
                        let (rect, response) = ui.allocate_exact_size(
                            ui.available_size().max(vec2(1., 1.)),
                            egui::Sense::click_and_drag(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Other,
                                response.enabled(),
                                &label,
                            )
                        });
                        if action.is_none()
                            && !ui.ctx().any_popup_open()
                            && !ui.ctx().text_edit_focused()
                        {
                            let navigation_allowed = response.has_focus()
                                || ui.ctx().memory(|memory| memory.focused().is_none());
                            action = ui.input(|input| review::keyboard(input, navigation_allowed));
                        }
                        let id = wanted[0];
                        let texture = self.inspection_thumbs.texture(id).cloned();
                        compare::paint(
                            ui,
                            rect,
                            texture.as_ref(),
                            self.inspection_thumbs.unavailable(id),
                            &label,
                        );
                        let swipe_id = response.id.with("swipe-origin");
                        if response.drag_started() {
                            if let Some(origin) = ui.input(|input| input.pointer.press_origin()) {
                                ui.ctx().data_mut(|data| data.insert_temp(swipe_id, origin));
                            }
                        }
                        if response.drag_stopped() {
                            let origin = ui
                                .ctx()
                                .data_mut(|data| data.remove_temp::<egui::Pos2>(swipe_id));
                            if let Some(delta) = ui.input(|input| {
                                input
                                    .pointer
                                    .interact_pos()
                                    .zip(origin)
                                    .map(|(end, start)| end - start)
                            }) {
                                if delta.x.abs() > 60. && delta.x.abs() > delta.y.abs() * 1.5 {
                                    action = Some(review::Action::Step(delta.x < 0.));
                                }
                            }
                        }
                        if let (Some(action), Some(catalog)) = (action, catalog) {
                            if let Err(error) = review.apply(catalog, action) {
                                self.error = Some(error);
                            }
                            ui.ctx().request_repaint();
                        }
                    }
                }
            });
        if close {
            self.inspection_thumbs.reset();
            self.browse.invalidate();
            self.refresh_assets();
        } else {
            self.inspection = Some(inspection);
            if let Some(id) = edit {
                self.open_photo(id);
            }
        }
    }
}

fn review_controls(ui: &mut egui::Ui, review: &mut review::Review) -> Option<review::Action> {
    let (current, total) = review.position();
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{current} of {total}"));
        for (forward, label) in [(false, "‹ Previous"), (true, "Next ›")] {
            if ui
                .add_enabled(
                    review.can_step(forward),
                    egui::Button::new(label).min_size(vec2(100., 44.)),
                )
                .clicked()
            {
                action = Some(review::Action::Step(forward));
            }
        }
        if ui
            .add(
                egui::Button::new(if review.advance {
                    "Auto-advance: On"
                } else {
                    "Auto-advance: Off"
                })
                .selected(review.advance)
                .min_size(vec2(140., 44.)),
            )
            .on_hover_text("Move to the next photo after a rating, flag or label.")
            .clicked()
        {
            review.advance = !review.advance;
        }
        if ui
            .add_enabled(
                review.can_undo(),
                egui::Button::new("Undo decision").min_size(vec2(120., 44.)),
            )
            .clicked()
        {
            action = Some(review::Action::Undo);
        }
    });
    action
}
