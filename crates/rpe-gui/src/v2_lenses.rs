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
    pub action_feedback: bool,
    pub overlay_color: u8,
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
            action_feedback: false,
            overlay_color: 0,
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
    crate::ui_settings_overlay::jump_target(
        "Colorblind mode",
        super::toggle(ui, &mut o.colorblind, "Colorblind mode"),
    )
    .on_hover_text("Adds distinguishing marks to color labels.");
    crate::ui_settings_overlay::jump_target(
        "Show recent actions",
        super::toggle(ui, &mut o.action_feedback, "Show recent actions"),
    )
    .on_hover_text(
        "Briefly show edits, navigation and keyboard shortcuts. Useful when recording the screen.",
    );
    ui.horizontal(|ui| {
        crate::ui_settings_overlay::jump_target(
            "Mask coverage color",
            ui.label("Mask coverage color"),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            super::dropdown("coverage color")
                .selected_text(color(o.overlay_color).0)
                .show_ui(ui, |ui| {
                    for (i, (label, _)) in COLORS.iter().enumerate() {
                        ui.selectable_value(&mut o.overlay_color, i as u8, *label);
                    }
                });
        });
    });
    clipping(ui);
    ui.add_space(8.);
    crate::ui_settings_overlay::heading(ui, "Lenses");
    crate::ui_settings_overlay::jump_target(
        "Open panels on hover",
        super::toggle(ui, &mut o.hover_open, "Open panels on hover"),
    );
    crate::ui_settings_overlay::jump_target(
        "Pin panels on click",
        super::toggle(ui, &mut o.auto_pin, "Pin panels on click"),
    );
    super::material::collapse_setting(ui);
    for (name, value, range, suffix) in [
        ("Button size", &mut o.size, 38..=54, " pt"),
        ("Arc depth", &mut o.depth, 0..=12, " pt"),
        ("Magnetic pull", &mut o.pull, 0..=100, "%"),
        ("Shadow motion", &mut o.image_motion, 0..=100, "%"),
        ("Magnetic growth", &mut o.growth, 0..=35, "%"),
    ] {
        ui.horizontal(|ui| {
            crate::ui_settings_overlay::jump_target(name, ui.label(name));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Slider::new(value, range).suffix(suffix))
            });
        });
    }
    ui.horizontal(|ui| {
        ui.label("Panel layout");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(crate::v2::destructive(ui, "Reset panel layout"))
                .clicked()
            {
                crate::v2_glass::PanelLayout::default().restore(ui.ctx());
                crate::v2_glass::close(ui.ctx());
            }
        });
    });
    restore(ui.ctx(), o);
}

const COLORS: &[(&str, [u8; 3])] = &[
    ("Red", [255, 60, 60]),
    ("Cyan", [40, 225, 255]),
    ("Yellow", [255, 222, 25]),
    ("Green", [30, 245, 100]),
    ("Magenta", [255, 60, 210]),
    ("White", [255; 3]),
    ("Black", [0; 3]),
];
fn color(value: u8) -> (&'static str, [u8; 3]) {
    COLORS.get(value as usize).copied().unwrap_or(COLORS[0])
}
pub(crate) fn coverage_tint(ctx: &Context) -> egui::Color32 {
    let [r, g, b] = color(options(ctx).overlay_color).1;
    egui::Color32::from_rgb(r, g, b)
}
#[test]
fn older_accessibility_settings_preserve_defaults() {
    let mut options: Options = serde_json::from_str(r#"{"colorblind":true}"#).unwrap();
    assert!(!options.action_feedback);
    assert_eq!(color(options.overlay_color), color(255));
    options.action_feedback = true;
    options.overlay_color = 1;
    let restored: Options = serde_json::from_value(serde_json::to_value(options).unwrap()).unwrap();
    assert!(restored.colorblind && restored.action_feedback);
    assert_eq!(color(restored.overlay_color).0, "Cyan");
}
