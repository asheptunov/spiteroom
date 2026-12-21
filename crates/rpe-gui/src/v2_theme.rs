//! Logical points throughout. Winit supplies the scale of the current monitor.
use egui::{
    vec2, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Id, Stroke, Style,
    TextStyle, ThemePreference,
};
use std::sync::Arc;

type Classic = (ThemePreference, Arc<Style>, f32);

#[cfg(all(test, debug_assertions))]
#[test]
fn reflow_does_not_draw_debug_outlines_across_workspace_switches() {
    let ctx = Context::default();
    let frame = |n: usize| {
        let out = ctx.run_ui(Default::default(), |ui| {
            let rect = egui::Rect::from_min_size(egui::pos2(50., 50.), vec2(99., 33.));
            ui.interact(rect, Id::new(("scope", n)), egui::Sense::hover());
        });
        out.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == Color32::RED && r.stroke.width == 2.)
        })
    };
    // Positive control reproduces egui's warning with a new scope in one slot.
    frame(0);
    assert!(frame(1));
    crate::configure_egui(&ctx);
    for (n, gallery) in [false, true, false].into_iter().enumerate() {
        super::enable(&ctx, gallery);
        assert!(!frame(n + 2));
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            assert!(!ctx.style_of(theme).debug.warn_if_rect_changes_id);
        }
    }
}

pub(super) fn switch(ctx: &Context, gallery: bool) {
    let key = Id::new("classic appearance");
    if gallery {
        let old = ctx.options(|o| (o.theme_preference, o.dark_style.clone(), o.zoom_factor));
        ctx.data_mut(|d| d.insert_temp(key, old));
        let (fonts, heading) = fonts();
        ctx.set_fonts(fonts);
        ctx.set_theme(egui::Theme::Dark);
        // set_fonts takes effect at the start of the next pass. A modal
        // opened in this pass still uses the previous font atlas.
        ctx.global_style_mut(|s| apply(s, FontFamily::Proportional));
        if heading != FontFamily::Proportional {
            let pending = Id::new("gallery font pending");
            let installed = pending.with("hook");
            let register = ctx.data_mut(|d| {
                d.insert_temp(pending, heading);
                let first = d.get_temp::<bool>(installed).is_none();
                d.insert_temp(installed, true);
                first
            });
            if register {
                ctx.on_end_pass(
                    "gallery font handoff",
                    Arc::new(move |ui| {
                        let ctx = ui.ctx();
                        if let Some(family) = ctx.data_mut(|d| d.remove_temp::<FontFamily>(pending))
                        {
                            if super::enabled(ctx) {
                                for theme in [egui::Theme::Dark, egui::Theme::Light] {
                                    ctx.style_mut_of(theme, |s| {
                                        for role in [TextStyle::Heading, TextStyle::Button] {
                                            if let Some(font) = s.text_styles.get_mut(&role) {
                                                font.family = family.clone();
                                            }
                                        }
                                    });
                                }
                                ctx.request_repaint();
                            }
                        }
                    }),
                );
            }
        }
    } else if let Some((theme, style, zoom)) = ctx.data_mut(|d| d.remove_temp::<Classic>(key)) {
        ctx.set_zoom_factor(zoom);
        ctx.options_mut(|o| {
            o.theme_preference = theme;
            o.dark_style = style;
        });
        // Classic uses the bundled egui fonts.
        ctx.set_fonts(FontDefinitions::default());
    }
}

fn fonts() -> (FontDefinitions, FontFamily) {
    let mut fonts = FontDefinitions::default();
    let mut heading = FontFamily::Proportional;
    let (regular, weight) = system_paths();
    for (path, name) in [(regular, "system"), (weight, "semibold")] {
        let Some(bytes) = path.and_then(|p| std::fs::read(p).ok()) else {
            continue;
        };
        // Retain the bundled symbol and emoji fallback chain.
        let mut family = fonts.families[&FontFamily::Proportional].clone();
        family.insert(0, name.into());
        if name == "semibold" {
            heading = FontFamily::Name(name.into());
        }
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.insert(heading.clone(), family);
    }
    (fonts, heading)
}

type Paths = (Option<std::path::PathBuf>, Option<std::path::PathBuf>);

#[cfg(windows)]
fn system_paths() -> Paths {
    let dir = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:/Windows".into())
        .join("Fonts");
    (Some(dir.join("segoeui.ttf")), Some(dir.join("seguisb.ttf")))
}

#[cfg(target_os = "macos")]
fn system_paths() -> Paths {
    (Some("/System/Library/Fonts/SFNS.ttf".into()), None)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_paths() -> Paths {
    (None, None)
}

fn apply(s: &mut Style, heading: FontFamily) {
    use TextStyle::*;
    s.animation_time = 0.21;
    s.text_styles.extend([
        (Small, FontId::proportional(14.)),
        (Body, FontId::proportional(16.)),
        (Button, FontId::new(16., heading.clone())),
        (Heading, FontId::new(21., heading)),
        (Monospace, FontId::monospace(15.)),
    ]);
    s.drag_value_text_style = Body;
    // egui reads tooltip timing from the global theme, even for popup rows.
    s.interaction.tooltip_grace_time = 0.;
    s.interaction.tooltip_delay = 0.45;
    s.spacing.interact_size.y = 34.;
    // Keep floating scrollbars off controls, including the expanded hover rim.
    s.spacing.scroll.floating_allocated_width = 15.;
    s.spacing.scroll.bar_width = 8.;
    s.spacing.item_spacing = vec2(8., 6.);
    s.spacing.button_padding = vec2(13., 7.);
    s.spacing.slider_rail_height = 3.;
    s.spacing.icon_width = 18.;
    s.spacing.menu_margin = 9.into();
    s.spacing.window_margin = 16.into();
    let v = &mut s.visuals;
    v.window_fill = Color32::from_rgba_unmultiplied(36, 36, 39, 248);
    v.window_corner_radius = 22.into();
    v.menu_corner_radius = 18.into();
    v.window_stroke = Stroke::new(1., Color32::from_white_alpha(50));
    v.weak_text_color = Some(Color32::from_gray(189));
    v.selection.bg_fill = Color32::from_rgb(80, 83, 91);
    v.selection.stroke = Stroke::new(1.5, Color32::WHITE);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke.color = Color32::from_gray(236);
    w.noninteractive.bg_stroke = Stroke::new(1., Color32::from_white_alpha(32));
    for (state, alpha) in [
        (&mut w.inactive, 16),
        (&mut w.hovered, 36),
        (&mut w.active, 52),
        (&mut w.open, 40),
    ] {
        state.corner_radius = 18.into();
        state.weak_bg_fill = Color32::from_white_alpha(alpha);
        state.fg_stroke.color = Color32::from_gray(247);
        state.bg_stroke = Stroke::new(1., Color32::from_white_alpha(alpha));
    }
    w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_white_alpha(150));
    w.active.bg_stroke = Stroke::new(1.0, Color32::WHITE);
}
