use eframe::egui::{self, vec2, Rect, Sense, Ui};
use rpe_core::develop::{ColorGrade, GradeWheel};

use super::{controls::local_adjustment, CONTROL};

// Use the same geometry, hue mapping and display colors as the desktop wheel.
#[path = "../../../crates/rpe-gui/src/color_wheel.rs"]
mod wheel;

#[derive(Clone, Copy, Default, PartialEq)]
enum Band {
    #[default]
    Shadows,
    Midtones,
    Highlights,
    Global,
}

impl Band {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Shadows, "Shadows"),
        (Self::Midtones, "Midtones"),
        (Self::Highlights, "Highlights"),
        (Self::Global, "Global"),
    ];

    fn wheel(self, grade: &mut ColorGrade) -> &mut GradeWheel {
        match self {
            Self::Shadows => &mut grade.shadows,
            Self::Midtones => &mut grade.midtones,
            Self::Highlights => &mut grade.highlights,
            Self::Global => &mut grade.global,
        }
    }
}

pub(super) fn show(ui: &mut Ui, grade: &mut ColorGrade, fine: bool, wide: bool) -> bool {
    let id = ui.id().with("grade-band");
    let mut band = ui.data(|data| data.get_temp::<Band>(id).unwrap_or_default());
    let columns = if ui.available_width() >= 380.0 { 4 } else { 2 };
    for bands in Band::ALL.chunks(columns) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - (columns - 1) as f32 * ui.spacing().item_spacing.x)
                / columns as f32;
            for &(candidate, label) in bands {
                if ui
                    .add_sized(
                        [width, CONTROL],
                        egui::Button::selectable(band == candidate, label),
                    )
                    .clicked()
                {
                    band = candidate;
                }
            }
        });
    }
    ui.data_mut(|data| data.insert_temp(id, band));
    let mut active = false;
    let mut selected = *band.wheel(grade);
    ui.vertical_centered(|ui| {
        let size = ui
            .available_width()
            .min(ui.clip_rect().height().clamp(80.0, 180.0));
        // Keep the same widget for both layouts. The surrounding scroller
        // permits the full wheel to be reached in a short bottom sheet.
        active = wheel::color_wheel(
            ui,
            ("wheel", band as u8),
            &mut selected.hue,
            &mut selected.sat,
            size,
        )
        .is_pointer_button_down_on();
    });
    let columns = if wide && ui.available_width() >= 350.0 {
        2
    } else {
        1
    };
    let width = ui.available_width();
    let column_width = (width - 12.0 * (columns - 1) as f32) / columns as f32;
    let mut row = Rect::NOTHING;
    for (index, (title, value, range, help)) in [
        (
            "Grade Hue",
            &mut selected.hue,
            0.0..=360.0,
            "Choose the tint color.",
        ),
        (
            "Grade Saturation",
            &mut selected.sat,
            0.0..=100.0,
            "Adjust the tint strength.",
        ),
        (
            "Grade Luminance",
            &mut selected.luma,
            -100.0..=100.0,
            "Adjust brightness within this tonal band.",
        ),
        (
            "Blending",
            &mut grade.blending,
            0.0..=100.0,
            "Adjust overlap between tonal bands.",
        ),
        (
            "Balance",
            &mut grade.balance,
            -100.0..=100.0,
            "Shift the reach of the shadow and highlight bands.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if index % columns == 0 {
            row = ui.allocate_exact_size(vec2(width, 88.0), Sense::hover()).0;
        }
        let rect = Rect::from_min_size(
            row.min + vec2((index % columns) as f32 * (column_width + 12.0), 0.0),
            vec2(column_width, 88.0),
        );
        active |= local_adjustment(ui, rect, title, value, range, help, fine);
    }
    *band.wheel(grade) = selected;
    if ui
        .add_enabled(
            *grade != ColorGrade::default(),
            egui::Button::new("Reset Color Grading").min_size(vec2(ui.available_width(), CONTROL)),
        )
        .clicked()
    {
        *grade = ColorGrade::default();
        active = false;
    }
    active
}

#[cfg(test)]
#[path = "tablet_grading_tests.rs"]
mod tests;
