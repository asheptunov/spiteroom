//! One draft shared by Classic and New UI, committed by Apply or Done.
use super::*;
use crate::{ui_settings_overlay::heading, v2};
use egui::{Align, Layout, Ui};

const PICK: &str = "Choose how to preview Exposure changes in Develop. A GPU can speed up supported V2 edits. Other edits use the CPU.";
const AUTO: &str = "Use a compatible GPU when available and the CPU for other edits.";
const CPU: &str = "Use the CPU for every slider preview, even when the display uses a GPU.";
const MANUAL: &str = concat!(
    "Use this GPU for the display and supported previews. Restart ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    " to switch GPUs."
);

impl Choice {
    fn label(&self) -> &str {
        match self {
            Self::Auto => "Auto",
            Self::Cpu => "CPU only",
            Self::Gpu(gpu) => &gpu.name,
        }
    }
}

impl Session {
    fn processing(&self) -> &'static str {
        if !self.enabled() {
            return "CPU";
        }
        match self.status {
            PreviewStatus::Ready => "GPU available",
            PreviewStatus::Gpu => "GPU",
            PreviewStatus::Cpu | PreviewStatus::Failed => "CPU",
        }
    }

    fn note(&self, draft: &Choice) -> Option<&'static str> {
        let h = &self.hardware;
        if draft == &Choice::Cpu {
            return None;
        }
        if h.recovery || self.status == PreviewStatus::Failed {
            return Some(concat!(
                "GPU previews stopped after a graphics error. Select Auto and restart ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                " to retry."
            ));
        }
        if h.glow {
            return Some(if cfg!(any(target_os = "windows", target_os = "macos")) {
                concat!(
                    "For GPU previews, choose New UI as the startup interface and restart ",
                    env!("RPE_BRAND_DISPLAY_NAME"),
                    "."
                )
            } else {
                "GPU previews require Direct3D 12 or Metal."
            });
        }
        if let Choice::Gpu(gpu) = draft {
            if !h.devices.contains(gpu) {
                return Some(
                    "The selected GPU is unavailable. Choose Auto to try another processor.",
                );
            }
            if h.active.as_ref() != Some(gpu) {
                return Some(concat!(
                    "Restart ",
                    env!("RPE_BRAND_DISPLAY_NAME"),
                    " to use this GPU for the display and slider previews."
                ));
            }
        } else if !h.auto_selected && h.active.is_some() {
            return Some(concat!(
                "Restart ",
                env!("RPE_BRAND_DISPLAY_NAME"),
                " to select the display GPU automatically."
            ));
        }
        if h.active.is_none() {
            return Some(concat!(
                env!("RPE_BRAND_DISPLAY_NAME"),
                " couldn’t find a compatible GPU for slider previews."
            ));
        }
        (self.status == PreviewStatus::Cpu && &self.choice == draft)
            .then_some("The last slider adjustment needed the CPU.")
    }
}

impl Edit {
    pub(crate) fn show(ui: &mut Ui, edit: &mut Option<Self>) {
        let session = ui
            .ctx()
            .data(|d| d.get_temp::<Session>(id()))
            .unwrap_or_default();
        let edit = edit.get_or_insert_with(|| Self {
            saved: session.choice.clone(),
            draft: session.choice.clone(),
        });

        heading(ui, "Develop previews");
        ui.horizontal(|ui| {
            let label = crate::ui_settings_overlay::jump_target(
                "Preview processor",
                v2::help(ui.label("Preview processor"), PICK),
            );
            v2::info(ui, PICK);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let width = ui.available_width().clamp(1., 320.);
                let selected = edit.draft.label().to_owned();
                let response = v2::dropdown("preview processor")
                    .width(width.min(150.))
                    .truncate()
                    .selected_text(&selected)
                    .show_ui(ui, |ui| {
                        let mut option = |value: Choice, help: &str| {
                            let text = value.label().to_owned();
                            v2::help(ui.selectable_value(&mut edit.draft, value, text), help);
                        };
                        option(Choice::Auto, AUTO);
                        for gpu in &session.hardware.devices {
                            option(Choice::Gpu(gpu.clone()), MANUAL);
                        }
                        option(Choice::Cpu, CPU);
                    })
                    .response
                    .labelled_by(label.id);
                v2::help(response, &format!("{PICK}\n{selected}"));
            });
        });
        if let Some(note) = session.note(&edit.draft) {
            ui.label(note);
        }
        ui.add_space(14.);
        heading(ui, "Current processors");
        value(
            ui,
            "Display",
            &session.hardware.display,
            "See which device draws the window.",
        );
        value(
            ui,
            "Slider previews",
            session.processing(),
            "See which processor handled the last slider drag in Develop.",
        );
        value(
            ui,
            "After release",
            "CPU",
            "Render the exact preview on the CPU when you stop dragging.",
        );
    }
}

fn value(ui: &mut Ui, name: &str, text: &str, hint: &str) {
    let text = if text.is_empty() { "Unavailable" } else { text };
    v2::setting_row(ui, name, hint, |ui| {
        v2::help(
            ui.add(egui::Label::new(text).truncate()),
            &format!("{hint}\n{text}"),
        );
    });
}
