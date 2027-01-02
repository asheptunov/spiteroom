use super::super::tablet::controls::local_adjustment;
use super::*;
use eframe::egui::{vec2, Button, Ui};
use rpe_core::develop::{RangeChannel, RangeMask};

impl Masking {
    pub(super) fn range_controls(
        &mut self,
        ui: &mut Ui,
        history: &mut EditHistory,
        index: usize,
    ) -> (bool, bool) {
        let component = self.selected_component;
        let Some(c) = history.working().masks[index].components.get(component) else {
            return (false, false);
        };
        let previous = c.range;
        let mut range = previous.unwrap_or_default();
        let (reset, changed, dragging) = ui
            .push_id("range-refinement", |ui| {
                controls(ui, &mut range, previous.is_some(), self.fine)
            })
            .inner;
        if reset || changed {
            history.working_mut().masks[index].components[component].range =
                (!reset).then_some(range);
            self.invalidate_texture();
        }
        (reset || changed, dragging)
    }
}

fn controls(ui: &mut Ui, range: &mut RangeMask, enabled: bool, fine: bool) -> (bool, bool, bool) {
    ui.separator();
    let mut reset = false;
    let open_id = ui.id().with("expanded");
    let help_id = ui.id().with("range-help");
    let mut show_help = ui.data(|data| data.get_temp::<bool>(help_id).unwrap_or(false));
    const HELP: &str = "Luma uses brightness. Red, Green and Blue use the intensity of their color channel. Set Low and High to choose the range. Feather softens its edges.";
    let mut expanded = ui
        .data(|data| data.get_temp::<bool>(open_id))
        .unwrap_or(enabled);
    ui.horizontal(|ui| {
        ui.strong("Refine");
        let help = ui.add_sized([44., 44.], Button::new("ⓘ"));
        help.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                show_help,
                "Range refinement help",
            )
        });
        if help.on_hover_text(HELP).clicked() {
            show_help = !show_help;
            ui.data_mut(|data| data.insert_temp(help_id, show_help));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let disclosure =
                ui.add_sized([44., 44.], Button::new(if expanded { "⌄" } else { "›" }));
            disclosure.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    if expanded {
                        "Collapse Refine"
                    } else {
                        "Expand Refine"
                    },
                )
            });
            if disclosure
                .on_hover_text(if expanded {
                    "Collapse Refine"
                } else {
                    "Expand Refine"
                })
                .clicked()
            {
                expanded = !expanded;
                ui.data_mut(|data| data.insert_temp(open_id, expanded));
            }
            reset = ui
                .add_enabled(enabled, Button::new("Reset").min_size(vec2(65., 44.)))
                .on_hover_text("Remove the range refinement")
                .clicked();
        });
    });
    if show_help {
        ui.label(egui::RichText::new(HELP).small().weak());
    }
    if !expanded {
        return (reset, false, false);
    }
    let previous = *range;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.;
        for (channel, label, description) in [
            (RangeChannel::Luminance, "Luma", "Refine by brightness"),
            (RangeChannel::Red, "Red", "Refine by red channel intensity"),
            (
                RangeChannel::Green,
                "Green",
                "Refine by green channel intensity",
            ),
            (
                RangeChannel::Blue,
                "Blue",
                "Refine by blue channel intensity",
            ),
        ] {
            let response = ui.add_sized(
                [width, 44.],
                Button::selectable(range.channel == channel, label),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    range.channel == channel,
                    format!("{label}: {description}"),
                )
            });
            if response.on_hover_text(description).clicked() {
                range.channel = channel;
            }
        }
    });
    let mut dragging = false;
    for (label, value, description) in [
        (
            "Low",
            &mut range.low,
            "Lower cutoff for the selected channel.",
        ),
        (
            "High",
            &mut range.high,
            "Upper cutoff for the selected channel.",
        ),
        (
            "Feather",
            &mut range.feather,
            "Soften the edges of the selected range.",
        ),
    ] {
        // The shared tablet slider uses 0–100 percent values.
        let row = ui
            .allocate_exact_size(vec2(ui.available_width(), 88.), egui::Sense::hover())
            .0;
        let mut percent = *value * 100.;
        let before = percent;
        dragging |= local_adjustment(ui, row, label, &mut percent, 0.0..=100.0, description, fine);
        if percent != before {
            *value = percent / 100.;
        }
    }
    (reset, *range != previous, dragging)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape,
    };
    use std::rc::Rc;

    fn frame(
        ctx: &Context,
        state: &mut Masking,
        history: &mut EditHistory,
        width: f32,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
                events,
                ..Default::default()
            },
            |ui| {
                CentralPanel::default().show_inside(ui, |ui| {
                    let (_, dragging) = state.range_controls(ui, history, 0);
                    if !dragging {
                        assert!(history.commit_as(rpe_catalog::DevelopAction::Mask));
                    }
                });
            },
        )
    }

    fn click(
        ctx: &Context,
        state: &mut Masking,
        history: &mut EditHistory,
        width: f32,
        label: &str,
    ) {
        let output = frame(ctx, state, history, width, vec![]);
        let point = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()).center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        press(ctx, state, history, width, point);
    }

    fn press(
        ctx: &Context,
        state: &mut Masking,
        history: &mut EditHistory,
        width: f32,
        point: Pos2,
    ) {
        assert!(point.x > 0. && point.x < width);
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            ctx,
            state,
            history,
            width,
            vec![Event::PointerMoved(point), event(true)],
        );
        frame(ctx, state, history, width, vec![event(false)]);
    }

    #[test]
    fn range_controls_refine_only_the_selected_component_and_persist() {
        for width in [270., 620.] {
            let dir = tempfile::tempdir().unwrap();
            let original = dir.path().join("fixture.dng");
            std::fs::write(
                &original,
                rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
            )
            .unwrap();
            let path = dir.path().join("catalog.rpedb");
            let catalog = Rc::new(rpe_catalog::Catalog::open(&path).unwrap());
            let id = rpe_catalog::import::import_files(
                &catalog,
                &[original],
                rpe_catalog::RollPolicy::First,
            )
            .unwrap()
            .imported[0];
            let asset = catalog.get(id).unwrap().unwrap();
            let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
            let geometry = MaskGeometry::Linear {
                start: [0., 0.],
                end: [1., 1.],
            };
            let mut mask = Mask::from_geometry(geometry.clone());
            mask.components.push(rpe_core::MaskComponent::new(geometry));
            history.working_mut().masks.push(mask);
            assert!(history.commit());
            let mut state = Masking::default();
            state.select_component(history.working(), 0, 1);
            let ctx = Context::default();
            frame(&ctx, &mut state, &mut history, width, vec![]);
            assert!(history.working().masks[0].components[1].range.is_none());
            click(&ctx, &mut state, &mut history, width, "ⓘ");
            let help = frame(&ctx, &mut state, &mut history, width, vec![]);
            assert!(help.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text().contains("Luma uses brightness"))));
            click(&ctx, &mut state, &mut history, width, "ⓘ");
            click(&ctx, &mut state, &mut history, width, "›");
            click(&ctx, &mut state, &mut history, width, "Red");
            assert_eq!(
                history.working().masks[0].components[1]
                    .range
                    .unwrap()
                    .channel,
                RangeChannel::Red
            );
            click(&ctx, &mut state, &mut history, width, "Luma");
            assert_eq!(
                history.working().masks[0].components[1]
                    .range
                    .unwrap()
                    .channel,
                RangeChannel::Luminance
            );
            click(&ctx, &mut state, &mut history, width, "Green");
            click(&ctx, &mut state, &mut history, width, "Blue");
            let range = history.working().masks[0].components[1].range.unwrap();
            assert_eq!(range.channel, RangeChannel::Blue);
            assert!(history.working().masks[0].components[0].range.is_none());
            assert!(history.undo());
            assert_eq!(
                history.working().masks[0].components[1]
                    .range
                    .unwrap()
                    .channel,
                RangeChannel::Green
            );
            assert!(history.redo());
            let output = frame(&ctx, &mut state, &mut history, width, vec![]);
            let rail_point = |label: &str, fraction: f32| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == label => Some(egui::pos2(
                            width * fraction,
                            Rect::from_min_size(t.pos, t.galley.size()).center().y + 44.,
                        )),
                        _ => None,
                    })
                    .unwrap()
            };
            press(
                &ctx,
                &mut state,
                &mut history,
                width,
                rail_point("Low", 0.25),
            );
            press(
                &ctx,
                &mut state,
                &mut history,
                width,
                rail_point("High", 0.75),
            );
            press(
                &ctx,
                &mut state,
                &mut history,
                width,
                rail_point("Feather", 0.5),
            );
            let range = history.working().masks[0].components[1].range.unwrap();
            assert!(range.low > 0.1 && range.low < 0.4, "{range:?}");
            assert!(range.high > 0.6 && range.high < 0.9, "{range:?}");
            assert!(range.feather > 0.35 && range.feather < 0.65, "{range:?}");
            assert!(history.undo());
            assert_eq!(
                history.working().masks[0].components[1]
                    .range
                    .unwrap()
                    .feather,
                0.25
            );
            assert!(history.redo());
            click(&ctx, &mut state, &mut history, width, "Reset");
            assert!(history.working().masks[0].components[1].range.is_none());
            assert!(history.undo());
            drop(history);
            drop(catalog);
            let catalog = rpe_catalog::Catalog::open(path).unwrap();
            assert_eq!(
                catalog.get(id).unwrap().unwrap().develop.masks[0].components[1].range,
                Some(range)
            );
        }
    }
}
