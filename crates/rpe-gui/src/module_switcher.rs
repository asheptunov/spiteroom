//! The Library / Develop module switcher (#410): the application's primary
//! navigation control, rendered as a band of its own.
//!
//! It used to be two `selectable_label`s inline in the menu strip, at
//! menu-item scale and in the menu's visual language, so the app's top-level
//! navigation read as a pair of minor menu entries. Here it gets its own row
//! below the menu bar, its own type scale, and hit targets sized for a control
//! a user reaches for constantly.
//!
//! That row is the app's masthead: the brand mark at its left edge, the tabs
//! centred on the window, and the caller's status/background-work cluster
//! pinned right. The menu strip above it is left as a thin utility row of
//! menus only. The mark lives here rather than in the menu strip because this
//! row is already tall enough to show it properly — up there it would have
//! driven the strip's height for a mark nobody could read.
//!
//! The widget is deliberately generic over [`Module`] rather than hard-coding
//! two tabs: `Module` is documented as growing (Map, Print, Export…), and the
//! band should absorb a third entry without a redesign.

use crate::{branding, Module};

/// Every module the switcher offers, in display order.
///
/// Not derived from `Module` itself — the engine's enum orders variants for
/// its own reasons, while this is a presentation decision that belongs to the
/// view. The cost of that choice is that a new `Module` variant does not
/// *fail to compile* here; `tests::every_module_is_offered` matches over the
/// variants exhaustively so one added without a tab fails that test instead.
pub const MODULES: [Module; 2] = [Module::Library, Module::Develop];

/// The tab label a user reads for a module.
pub fn label(module: Module) -> &'static str {
    match module {
        Module::Library => "Library",
        Module::Develop => "Develop",
    }
}

/// Why a module is unavailable, shown on hover so a dead tab explains itself
/// rather than just failing to respond.
pub fn disabled_reason(module: Module) -> &'static str {
    match module {
        Module::Library => "",
        Module::Develop => "Select a photo to develop it",
    }
}

/// Tab type scale, relative to the body text height. The switcher is the
/// primary control on screen, so it reads a step above menu text.
const LABEL_SCALE: f32 = 1.25;

/// Minimum tab width, in units of body text height. Short labels ("Map") would
/// otherwise get a hit target far smaller than their neighbours; a floor keeps
/// the band even and every target comfortable.
const MIN_TAB_WIDTH: f32 = 7.0;

/// Padding above and below a tab's label, in units of body text height.
/// Generous by egui's defaults — this is the acceptance criterion about hit
/// targets being comfortable at the default UI scale.
const TAB_PADDING_Y: f32 = 0.45;

/// Thickness of the active tab's underline, in points at default scale.
const UNDERLINE: f32 = 2.0;

/// The eye band's height in this row, in units of body text height.
///
/// The band grows sideways, so this sets how much of the cat there is to see.
/// The row is already tall enough for the tabs, so unlike in the old menu
/// strip the mark can read properly without driving the bar's height.
const MARK_SCALE: f32 = 2.0;

/// Draw the switcher band and return the module a click selected, if any.
///
/// `active` is the current module; `enabled` decides per module whether its tab
/// can be clicked (Develop needs a photo). The caller applies the returned
/// selection — this widget owns no state, so it stays testable and can't drift
/// from the session.
pub fn switcher_ui(
    ui: &mut egui::Ui,
    active: Module,
    enabled: impl Fn(Module) -> bool,
) -> Option<Module> {
    let mut clicked = None;
    let unit = ui.text_style_height(&egui::TextStyle::Body);

    ui.horizontal(|ui| {
        // The band's full width, captured before the mark consumes any of it:
        // the tabs centre on the *window*, not on the space the mark leaves.
        // Centring on the remainder would push them right by half the mark.
        let full_width = ui.available_width();

        // The cat anchors the left of this row. It shares the band with the
        // tabs rather than sitting up in the menu strip, so the brand, the
        // primary navigation, and the status all read as one masthead.
        branding::eye_band(ui, unit * MARK_SCALE);

        let tabs = MODULES.len() as f32;
        let tab_width = unit * MIN_TAB_WIDTH;
        let spacing = ui.spacing().item_spacing.x;
        let band = tabs * tab_width + (tabs - 1.0) * spacing;
        let consumed = full_width - ui.available_width();
        let indent = ((full_width - band) / 2.0 - consumed).max(0.0);
        ui.add_space(indent);

        for module in MODULES {
            if let Some(selected) = tab_ui(ui, module, active, &enabled, unit, tab_width) {
                clicked = Some(selected);
            }
        }
    });

    clicked
}

/// One tab. Split out so `switcher_ui` stays legible and the per-tab states
/// (active, available, disabled) live in one place.
fn tab_ui(
    ui: &mut egui::Ui,
    module: Module,
    active: Module,
    enabled: &impl Fn(Module) -> bool,
    unit: f32,
    width: f32,
) -> Option<Module> {
    let is_active = module == active;
    let is_enabled = enabled(module);

    let text = egui::RichText::new(label(module))
        .size(unit * LABEL_SCALE)
        .strong();
    // The underline is drawn inside the tab's own rect, so the height has to
    // carry it: anything painted past `min_rect` is outside the ui's clip
    // rect and gets cut away, which is not obvious on screen because the
    // surviving sliver looks like the panel's separator.
    let button = egui::Button::new(text)
        .min_size(egui::vec2(
            width,
            unit * LABEL_SCALE + unit * TAB_PADDING_Y * 2.0 + UNDERLINE * 2.0,
        ))
        // The active tab is filled and the rest are flat, so which module is
        // live is unambiguous without reading the labels.
        .frame(is_active);

    let response = ui.add_enabled(is_enabled, button);
    let reason = disabled_reason(module);
    // An empty reason would still open a blank tooltip box — egui's
    // `on_disabled_hover_text` has no early-out for empty text.
    let response = if is_enabled || reason.is_empty() {
        response
    } else {
        response.on_disabled_hover_text(reason)
    };

    if is_active {
        underline(ui, &response);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            4,
            egui::Stroke::new(2., ui.visuals().strong_text_color()),
            egui::StrokeKind::Inside,
        );
    }

    (crate::mouse_click::clicked(&response) && !is_active).then_some(module)
}

/// Underline the active tab, so the selection survives themes and colour-vision
/// differences that a fill alone would not carry.
fn underline(ui: &mut egui::Ui, response: &egui::Response) {
    let rect = response.rect;
    // Inside the tab's rect, in the space its height reserves for this.
    // Painting below `rect.bottom()` puts the line outside the ui's clip rect,
    // which silently cuts it in half (and away entirely on a resize frame).
    let y = rect.bottom() - UNDERLINE;
    ui.painter().hline(
        rect.x_range(),
        y,
        egui::Stroke::new(UNDERLINE, ui.visuals().selection.bg_fill),
    );
}

#[cfg(test)]
#[path = "module_switcher_tests.rs"]
mod tests;
