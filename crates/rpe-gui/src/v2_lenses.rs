use egui::{Context, Id, Ui};
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub size: u8,
    pub depth: u8,
    pub growth: u8,
    pub pull: u8,
    pub image_motion: u8,
    pub hover_open: bool,
    pub auto_pin: bool,
    pub colorblind: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            size: 45,
            depth: 4,
            growth: 23,
            pull: 40,
            image_motion: 25,
            hover_open: false,
            auto_pin: false,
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
    o.pull = o.pull.min(100);
    o.image_motion = o.image_motion.min(100);
    o.growth = o.growth.min(35);
    ctx.data_mut(|d| d.insert_temp(Id::new("lens options"), o));
}
pub(crate) fn colorblind(ctx: &Context) -> bool {
    options(ctx).colorblind
}
pub(crate) fn lens_settings(ui: &mut Ui, clipping: impl FnOnce(&mut Ui)) {
    let mut o = options(ui.ctx());
    crate::ui_settings_overlay::heading(ui, "Accessibility");
    super::material::motion_setting(ui);
    super::toggle(ui, &mut o.colorblind, "Colorblind mode")
        .on_hover_text("Adds distinguishing marks to color labels.");
    clipping(ui);
    ui.add_space(8.);
    crate::ui_settings_overlay::heading(ui, "Lenses");
    super::toggle(ui, &mut o.hover_open, "Open panels on hover");
    super::toggle(ui, &mut o.auto_pin, "Pin panels on click");
    super::material::collapse_setting(ui);
    for (name, value, range, suffix) in [
        ("Button size", &mut o.size, 38..=54, " pt"),
        ("Arc depth", &mut o.depth, 0..=12, " pt"),
        ("Magnetic pull", &mut o.pull, 0..=100, "%"),
        ("Shadow motion", &mut o.image_motion, 0..=100, "%"),
        ("Magnetic growth", &mut o.growth, 0..=35, "%"),
    ] {
        ui.horizontal(|ui| {
            ui.label(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Slider::new(value, range).suffix(suffix))
            });
        });
    }
    ui.horizontal(|ui| {
        ui.label("Panel layout");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Reset panel layout").clicked() {
                crate::v2_glass::PanelLayout::default().restore(ui.ctx());
                crate::v2_glass::close(ui.ctx());
            }
        });
    });
    restore(ui.ctx(), o);
}
