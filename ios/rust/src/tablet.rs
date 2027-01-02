use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Painter, Rect, RichText, Stroke,
    StrokeKind, Ui, UiBuilder,
};

use super::{photo::DetailState, viewport::Zoom};

#[path = "tablet_controls.rs"]
mod controls;
use controls::{adjustment, glass_button};

const MATTE: Color32 = Color32::from_gray(22);
const INK: Color32 = Color32::from_gray(246);
const SECONDARY: Color32 = Color32::from_gray(180);
const GLASS: Color32 = Color32::from_rgb(39, 39, 42);
const RIM: Color32 = Color32::from_rgba_premultiplied(37, 37, 37, 37);
const CONTROL: f32 = 44.0;

pub(super) struct TabletLayout {
    header: Rect,
    pub canvas: Rect,
    pub panel: Option<LightPanel>,
}

pub(super) struct LightPanel {
    rect: Rect,
    side_by_side: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Edits {
    pub exposure: f32,
    pub contrast: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Knob {
    Exposure,
    Contrast,
}

pub(super) enum HeaderAction {
    Back,
    Fit,
    Actual,
    ToggleAdjustments,
}

impl TabletLayout {
    pub fn new(content: Rect, adjustments_open: bool) -> Self {
        let inset = if content.width() < 520.0 { 12.0 } else { 20.0 };
        let content = content.shrink2(vec2(inset, 10.0));
        let header = Rect::from_min_size(content.min, vec2(content.width(), 54.0));
        let mut canvas = Rect::from_min_max(
            pos2(content.left(), header.bottom() + 12.0),
            content.right_bottom(),
        );
        let panel = adjustments_open.then(|| {
            let rect = if canvas.width() >= 960.0 && canvas.height() >= 280.0 {
                let width = (canvas.width() * 0.26).clamp(262.0, 310.0);
                let rect = Rect::from_center_size(
                    pos2(canvas.right() - width * 0.5, canvas.center().y),
                    vec2(width, 220.0),
                );
                canvas.max.x = rect.left() - 18.0;
                rect
            } else {
                let side_by_side =
                    canvas.width() >= 530.0 || (canvas.height() < 435.0 && canvas.width() >= 290.0);
                let height = if side_by_side { 134.0 } else { 214.0 };
                let width = canvas.width().min(650.0);
                let rect = Rect::from_center_size(
                    pos2(canvas.center().x, canvas.bottom() - height * 0.5),
                    vec2(width, height),
                );
                canvas.max.y = rect.top() - 12.0;
                return LightPanel { rect, side_by_side };
            };
            LightPanel {
                rect,
                side_by_side: false,
            }
        });
        Self {
            header,
            canvas,
            panel,
        }
    }

    pub fn header(
        &self,
        ui: &mut Ui,
        filename: &str,
        size: Option<[usize; 2]>,
        zoom: Zoom,
        scale: Option<f32>,
        can_go_back: bool,
    ) -> Option<HeaderAction> {
        let bar = self.header;
        let compact = bar.width() < 460.0;
        let lens_size = if compact { CONTROL } else { 101.0 };
        let zoom_size = if compact { 100.0 } else { 120.0 };
        let lens = Rect::from_min_size(
            pos2(bar.right() - lens_size, bar.center().y - CONTROL * 0.5),
            vec2(lens_size, CONTROL),
        );
        let selector = Rect::from_min_size(
            pos2(lens.left() - 8.0 - zoom_size, lens.top()),
            vec2(zoom_size, CONTROL),
        );
        let back_width = if can_go_back { 86.0 } else { 0.0 };
        let title = Rect::from_min_max(
            bar.min + vec2(2.0 + back_width, 6.0),
            pos2(selector.left() - 8.0, bar.bottom()),
        );
        title_block(ui, title, filename, size, scale, compact);

        glass(ui.painter(), selector, 22);
        let mut action = None;
        if can_go_back {
            let back = Rect::from_min_size(pos2(bar.left(), selector.top()), vec2(78.0, CONTROL));
            if glass_button(ui, back, "‹ Photos", "Back to photos", false, false) {
                action = Some(HeaderAction::Back);
            }
        }
        ui.add_enabled_ui(size.is_some(), |ui| {
            let split = selector.center().x;
            let fit = Rect::from_min_max(selector.min, pos2(split, selector.bottom()));
            let actual = Rect::from_min_max(pos2(split, selector.top()), selector.max);
            if glass_button(
                ui,
                fit,
                "Fit",
                "Fit photo to view",
                zoom == Zoom::Fit,
                false,
            ) {
                action = Some(HeaderAction::Fit);
            }
            if glass_button(
                ui,
                actual,
                "1:1",
                "One display pixel per source pixel",
                zoom == Zoom::Actual,
                false,
            ) {
                action = Some(HeaderAction::Actual);
            }
        });
        ui.add_enabled_ui(size.is_some(), |ui| {
            if glass_button(
                ui,
                lens,
                if compact { "" } else { "Adjust" },
                "Adjust",
                self.panel.is_some(),
                true,
            ) {
                action = Some(HeaderAction::ToggleAdjustments);
            }
        });
        action
    }
}

impl LightPanel {
    pub fn show(&self, ui: &mut Ui, edits: &mut Edits, active: &mut Option<Knob>) -> bool {
        let rect = self.rect;
        glass(ui.painter(), rect, 22);
        let content = rect.shrink2(vec2(if rect.width() < 400.0 { 13.0 } else { 17.0 }, 7.0));
        let action = Rect::from_min_size(
            pos2(content.right() - 63.0, content.top()),
            vec2(63.0, CONTROL),
        );
        let changed = *edits != Edits::default();
        ui.painter().text(
            pos2(content.left() + 1.0, action.center().y),
            Align2::LEFT_CENTER,
            "Light",
            FontId::proportional(20.0),
            if active.is_some() { SECONDARY } else { INK },
        );
        let reset = ui
            .add_enabled_ui(changed, |ui| {
                ui.set_opacity(if active.is_some() { 0.48 } else { 1.0 });
                glass_button(ui, action, "Reset", "Reset Light adjustments", false, false)
            })
            .inner;
        if reset {
            *edits = Edits::default();
        }

        let row = Rect::from_min_size(
            pos2(content.left(), action.bottom()),
            vec2(content.width(), 76.0),
        );
        let (exposure, contrast) = if self.side_by_side {
            let middle = row.center().x;
            (
                Rect::from_min_max(row.min, pos2(middle - 10.0, row.bottom())),
                Rect::from_min_max(pos2(middle + 10.0, row.top()), row.max),
            )
        } else {
            (row, row.translate(vec2(0.0, 77.0)))
        };
        let before = *edits;
        let exposure_drag = adjustment(ui, exposure, Knob::Exposure, &mut edits.exposure, *active);
        let contrast_drag = adjustment(ui, contrast, Knob::Contrast, &mut edits.contrast, *active);
        *active = if exposure_drag {
            Some(Knob::Exposure)
        } else if contrast_drag {
            Some(Knob::Contrast)
        } else {
            None
        };
        reset || before != *edits
    }
}

pub(super) fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|style| {
        style.spacing.interact_size.y = CONTROL;
        style.spacing.item_spacing = vec2(8.0, 5.0);
        style.spacing.slider_rail_height = 3.0;
        style.visuals.panel_fill = MATTE;
        style.visuals.window_fill = GLASS;
        style.visuals.window_corner_radius = 22.into();
        style.visuals.override_text_color = Some(INK);
        style.visuals.weak_text_color = Some(SECONDARY);
        style.visuals.selection.bg_fill = Color32::from_gray(84);
        style.visuals.selection.stroke = Stroke::new(1.0, INK);
        style.visuals.widgets.inactive.corner_radius = 12.into();
        style.visuals.widgets.hovered.corner_radius = 12.into();
        style.visuals.widgets.active.corner_radius = 12.into();
    });
}

pub(super) fn detail_status(ui: &Ui, area: Rect, state: DetailState) {
    let label = match state {
        DetailState::Preview => "Fit preview".into(),
        DetailState::Loading => "Loading detail…".into(),
        DetailState::Refining(scale) => format!("Refining detail · 1:{scale}"),
        DetailState::Ready(1) => "Native detail".into(),
        DetailState::Ready(scale) => format!("Detail · 1:{scale}"),
        DetailState::Unavailable => "Detail unavailable".into(),
    };
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(label, FontId::proportional(13.0), INK);
    let rect = Rect::from_min_size(
        area.left_bottom() + vec2(12.0, -40.0),
        galley.size() + vec2(22.0, 12.0),
    );
    glass(painter, rect, 14);
    painter.galley(rect.min + vec2(11.0, 6.0), galley, INK);
}

pub(super) fn empty_canvas(ui: &mut Ui, rect: Rect, error: Option<&str>) {
    let content = Rect::from_center_size(rect.center(), vec2(rect.width().min(430.0), 84.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("preview-status")
            .max_rect(content)
            .layout(Layout::top_down(Align::Center)),
    );
    child.set_clip_rect(rect);
    if let Some(error) = error {
        child.label(RichText::new("Could not open photo").color(INK).size(18.0));
        child.label(RichText::new(error).color(SECONDARY).size(14.0));
    } else {
        child.add(egui::Spinner::new().size(24.0).color(SECONDARY));
        child.label(RichText::new("Opening RAW…").color(SECONDARY).size(14.0));
    }
}

fn title_block(
    ui: &mut Ui,
    rect: Rect,
    filename: &str,
    size: Option<[usize; 2]>,
    scale: Option<f32>,
    compact: bool,
) {
    let mut child = ui.new_child(UiBuilder::new().id_salt("filename").max_rect(rect));
    child.set_clip_rect(rect);
    child.spacing_mut().item_spacing.y = 3.0;
    child.add(
        egui::Label::new(
            RichText::new(filename)
                .size(if compact { 17.0 } else { 24.0 })
                .strong(),
        )
        .truncate(),
    );
    if let (Some([width, height]), Some(scale)) = (size, scale) {
        let info = format!("{width} × {height}  ·  {:.0}%", scale * 100.0);
        child.add(egui::Label::new(RichText::new(info).size(13.0).color(SECONDARY)).truncate());
    }
}

fn glass(painter: &Painter, rect: Rect, radius: u8) {
    let shadow = egui::epaint::Shadow {
        offset: [0, 5],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(104),
    };
    painter.add(shadow.as_shape(rect, radius));
    painter.rect(
        rect,
        radius,
        GLASS,
        Stroke::new(1.0, RIM),
        StrokeKind::Inside,
    );
}
