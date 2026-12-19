use egui::{Context, Id, Ui};
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub size: u8,
    pub depth: u8,
    pub growth: u8,
    pub colorblind: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            size: 45,
            depth: 4,
            growth: 23,
            colorblind: false,
        }
    }
}
pub(crate) fn options(ctx: &Context) -> Options {
    ctx.data(|d| d.get_temp(Id::new("lens options")).unwrap_or_default())
}
pub(crate) fn restore(ctx: &Context, mut o: Options) {
    o.size = o.size.clamp(38, 54);
    o.depth = o.depth.min(12);
    o.growth = o.growth.min(35);
    ctx.data_mut(|d| d.insert_temp(Id::new("lens options"), o));
}
pub(crate) fn colorblind(ctx: &Context) -> bool {
    options(ctx).colorblind
}
pub(crate) fn lens_settings(ui: &mut Ui) {
    let mut o = options(ui.ctx());
    super::toggle(ui, &mut o.colorblind, "Colorblind mode")
        .on_hover_text("Adds distinguishing marks to color labels.");
    ui.add_space(8.);
    crate::ui_settings_overlay::heading(ui, "Lenses");
    for (name, value, range, suffix) in [
        ("Button size", &mut o.size, 38..=54, " pt"),
        ("Arc depth", &mut o.depth, 0..=12, " pt"),
        ("Magnetic growth", &mut o.growth, 0..=35, "%"),
    ] {
        ui.horizontal(|ui| {
            ui.label(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Slider::new(value, range).suffix(suffix))
            });
        });
    }
    restore(ui.ctx(), o);
}
