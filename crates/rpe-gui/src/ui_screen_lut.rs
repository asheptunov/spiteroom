//! Small synthetic output profiles for the proof and export controls.
use moxcms::{ColorProfile, LutDataType, LutStore, LutType, LutWarehouse, Matrix3d, ProfileClass};

fn table(color: [u16; 3]) -> LutWarehouse {
    let curve = LutStore::Store16([0, u16::MAX].repeat(3));
    LutWarehouse::Lut(LutDataType {
        num_input_channels: 3,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: curve.clone(),
        clut_table: LutStore::Store16(color.repeat(8)),
        output_table: curve,
        lut_type: LutType::Lut16,
    })
}

pub(crate) fn profile(perceptual: Option<bool>, reverse: bool) -> Vec<u8> {
    let mut p = ColorProfile::new_srgb();
    p.profile_class = ProfileClass::OutputDevice;
    p.cicp = None;
    if let Some(perceptual) = perceptual {
        let t = Some(table([16384, 32768, 49152]));
        if perceptual {
            p.lut_b_to_a_perceptual = t;
        } else {
            p.lut_b_to_a_colorimetric = t;
        }
    }
    if reverse {
        p.lut_a_to_b_colorimetric = Some(table([0; 3]));
    }
    p.encode().unwrap()
}

// AccessKit bounds are in physical pixels, while pointer events use points.
pub(crate) fn click<T>(h: &egui_kittest::Harness<'_, T>, label: &str) {
    use egui_kittest::kittest::Queryable;
    let pos = h.get_by_label(label).rect().center() / h.ctx.pixels_per_point();
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
}
