use eframe::egui::{
    self, pos2, vec2, Align, Color32, FontId, Layout, Painter, Rect, RichText, Stroke, StrokeKind,
    Ui, UiBuilder,
};

use super::{
    develop_navigation::{Direction, Navigation},
    edit_history::EditHistory,
    photo::DetailState,
    process_ui::ProcessUi,
    viewport::Zoom,
};
pub(super) use rpe_core::develop::controls::Adjustment as Knob;
use rpe_core::{develop::controls::Adjustment, WhiteBalance};

#[path = "tablet_controls.rs"]
pub(super) mod controls;
use controls::{adjustment, glass_button};
#[path = "tablet_detail_controls.rs"]
mod detail_controls;
#[path = "tablet_grading.rs"]
mod grading;
#[path = "tablet_switch.rs"]
pub(super) mod switch;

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
    navigation: Option<Rect>,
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
pub(super) enum ActiveControl {
    Adjustment(Knob),
    Grade,
}

#[derive(Clone, Copy, Default, PartialEq, Hash)]
pub(super) enum Lens {
    #[default]
    Light,
    Color,
    Grading,
    Detail,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HeaderAction {
    Back,
    Export,
    Fit,
    Actual,
    ToggleAdjustments,
    ToggleMasking,
    ToggleSoftProof,
    Versions,
    Info,
    ToggleCrop,
}

impl TabletLayout {
    pub fn new(content: Rect, adjustments_open: bool, navigate: bool) -> Self {
        let inset = if content.width() < 520.0 { 12.0 } else { 20.0 };
        let content = content.shrink2(vec2(inset, 10.0));
        let header_height = if content.width() < 660.0 { 104.0 } else { 54.0 };
        let header = Rect::from_min_size(content.min, vec2(content.width(), header_height));
        let mut canvas = Rect::from_min_max(
            pos2(content.left(), header.bottom() + 12.0),
            content.right_bottom(),
        );
        let panel = adjustments_open.then(|| {
            let rect = if canvas.width() >= 960.0 && canvas.height() >= 280.0 {
                let width = (canvas.width() * 0.26).clamp(262.0, 310.0);
                let rect = Rect::from_center_size(
                    pos2(canvas.right() - width * 0.5, canvas.center().y),
                    vec2(width, canvas.height().min(650.0)),
                );
                canvas.max.x = rect.left() - 18.0;
                rect
            } else {
                let side_by_side =
                    canvas.width() >= 530.0 || (canvas.height() < 435.0 && canvas.width() >= 290.0);
                let height = (canvas.height() * 0.48).clamp(200.0, 390.0);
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
        let navigation = navigate.then(|| {
            let rect = Rect::from_center_size(
                pos2(canvas.center().x, canvas.bottom() - CONTROL * 0.5),
                vec2(canvas.width().min(248.0), CONTROL),
            );
            canvas.max.y = rect.top() - 8.0;
            rect
        });
        Self {
            header,
            canvas,
            panel,
            navigation,
        }
    }

    pub fn has_navigation(&self) -> bool {
        self.navigation.is_some()
    }

    pub fn navigation(&self, ui: &mut Ui, navigation: Navigation) -> Option<Direction> {
        let row = self.navigation?;
        glass(ui.painter(), row, 22);
        let half = (row.width() - 8.0) * 0.5;
        let previous = Rect::from_min_size(row.min, vec2(half, CONTROL));
        let next = Rect::from_min_size(pos2(row.right() - half, row.top()), vec2(half, CONTROL));
        let previous_clicked = ui
            .add_enabled_ui(navigation.previous, |ui| {
                glass_button(ui, previous, "‹ Previous", "Previous photo", false, false)
            })
            .inner;
        let next_clicked = ui
            .add_enabled_ui(navigation.next, |ui| {
                glass_button(ui, next, "Next ›", "Next photo", false, false)
            })
            .inner;
        if previous_clicked {
            Some(Direction::Previous)
        } else if next_clicked {
            Some(Direction::Next)
        } else {
            None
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
        back_to_compare: bool,
        masking: bool,
        proof_panel: bool,
        can_export: bool,
        crop_active: bool,
        can_show_info: bool,
        staged_mask: bool,
    ) -> Option<HeaderAction> {
        let bar = self.header;
        let compact = bar.width() < 660.0;
        let stacked = bar.height() > 54.0;
        let controls_y = if stacked {
            bar.bottom() - CONTROL
        } else {
            bar.center().y - CONTROL * 0.5
        };
        let tools_width = 128.0;
        let tools = Rect::from_min_size(
            pos2(bar.right() - tools_width, controls_y),
            vec2(tools_width, CONTROL),
        );
        let zoom_size = if compact { 100.0 } else { 120.0 };
        let selector = Rect::from_min_size(
            pos2(tools.left() - 8.0 - zoom_size, controls_y),
            vec2(zoom_size, CONTROL),
        );
        let back_width = if can_go_back {
            if back_to_compare {
                102.0
            } else {
                86.0
            }
        } else {
            0.0
        };
        let title = if stacked {
            Rect::from_min_max(
                bar.min + vec2(2.0 + back_width, 2.0),
                pos2(bar.right(), controls_y),
            )
        } else {
            Rect::from_min_max(
                bar.min + vec2(2.0 + back_width, 6.0),
                pos2(selector.left() - 8.0, bar.bottom()),
            )
        };
        title_block(ui, title, filename, size, scale, compact);

        glass(ui.painter(), selector, 22);
        let mut action = None;
        if can_go_back {
            let back = Rect::from_min_size(
                pos2(bar.left(), if stacked { bar.top() } else { selector.top() }),
                vec2(if back_to_compare { 94.0 } else { 78.0 }, CONTROL),
            );
            let (label, help) = if back_to_compare {
                ("‹ Compare", "Back to comparison")
            } else {
                ("‹ Photos", "Back to photos")
            };
            if glass_button(ui, back, label, help, false, false) {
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
        let label = if crop_active {
            "Crop"
        } else if masking {
            "Masking"
        } else if proof_panel {
            "Soft proof"
        } else if self.panel.is_some() {
            "Adjust"
        } else {
            "Tools"
        };
        let mut tools_ui = ui.new_child(UiBuilder::new().id_salt("develop-tools").max_rect(tools));
        tools_ui.spacing_mut().interact_size = tools.size();
        tools_ui.menu_button(format!("{label} ..."), |ui| {
            for (label, enabled, selected) in [
                (
                    "Adjust",
                    size.is_some() && !crop_active,
                    HeaderAction::ToggleAdjustments,
                ),
                (
                    "Masking",
                    size.is_some() && !crop_active,
                    HeaderAction::ToggleMasking,
                ),
                ("Crop", size.is_some(), HeaderAction::ToggleCrop),
                ("Soft proof", !crop_active, HeaderAction::ToggleSoftProof),
                ("Versions", !crop_active, HeaderAction::Versions),
                ("Info", can_show_info && !crop_active, HeaderAction::Info),
                ("Export", can_export, HeaderAction::Export),
            ] {
                if ui
                    .add_enabled(
                        enabled && !staged_mask,
                        egui::Button::new(label).min_size(vec2(120.0, CONTROL)),
                    )
                    .clicked()
                {
                    action = Some(selected);
                    ui.close();
                }
            }
        });
        action
    }
}

impl LightPanel {
    pub fn show_proof(
        &self,
        ui: &mut Ui,
        proof: &mut super::proof::Proof,
    ) -> super::proof::ControlResult {
        glass(ui.painter(), self.rect, 22);
        let content = self.rect.shrink2(vec2(13.0, 7.0));
        let mut panel = ui.new_child(UiBuilder::new().id_salt("proof-controls").max_rect(content));
        panel.set_clip_rect(content);
        proof.controls(&mut panel)
    }

    pub fn show_masking(
        &self,
        ui: &mut Ui,
        state: &mut super::masking::Masking,
        history: &mut EditHistory,
        worker: Option<&crate::render::RenderWorker>,
    ) -> bool {
        glass(ui.painter(), self.rect, 22);
        let content = self.rect.shrink2(vec2(13.0, 7.0));
        let mut panel = ui.new_child(
            UiBuilder::new()
                .id_salt("masking-controls")
                .max_rect(content),
        );
        panel.set_clip_rect(content);
        state.show(&mut panel, history, worker, self.side_by_side)
    }

    pub fn show_crop(
        &self,
        ui: &mut Ui,
        edit: &mut super::crop_edit::CropEdit,
        history: &mut EditHistory,
        aspect: f32,
        ready: bool,
    ) -> super::crop_ui::Command {
        glass(ui.painter(), self.rect, 22);
        let content = self.rect.shrink2(vec2(13.0, 7.0));
        let mut panel = ui.new_child(UiBuilder::new().id_salt("crop-controls").max_rect(content));
        panel.set_clip_rect(content);
        super::crop_ui::controls(&mut panel, edit, history, aspect, ready)
    }

    pub fn show(
        &self,
        ui: &mut Ui,
        history: &mut EditHistory,
        active: &mut Option<ActiveControl>,
        lens: &mut Lens,
        before: &mut bool,
        as_shot: (f32, f32),
        fine_detail_supported: bool,
        process: &mut ProcessUi,
    ) -> bool {
        let rect = self.rect;
        glass(ui.painter(), rect, 22);
        let content = rect.shrink2(vec2(13.0, 7.0));
        let mut panel = ui.new_child(UiBuilder::new().id_salt("controls").max_rect(content));
        panel.set_clip_rect(content);
        let previous = history.working().clone();
        let compared = *before;
        let fine_id = panel.id().with("fine-adjustments");
        let mut fine = panel.data(|data| data.get_temp::<bool>(fine_id).unwrap_or(false));
        panel.horizontal(|ui| {
            let width = (ui.available_width() - 3.0 * ui.spacing().item_spacing.x) / 4.0;
            for (candidate, label) in [
                (Lens::Light, "Light"),
                (Lens::Color, "Color"),
                (Lens::Grading, "Grading"),
                (Lens::Detail, "Detail"),
            ] {
                if ui
                    .add_sized(
                        [width, CONTROL],
                        egui::Button::selectable(*lens == candidate, label),
                    )
                    .clicked()
                {
                    *lens = candidate;
                }
            }
        });
        let help_id = panel.id().with("adjustment-help");
        let inline_help = panel.available_width() >= 285.0;
        panel.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if ui
                .add_enabled_ui(history.can_undo(), |ui| {
                    ui.add_sized([44.0, CONTROL], egui::Button::new("Undo"))
                })
                .inner
                .clicked()
            {
                history.undo();
            }
            if ui
                .add_enabled_ui(history.can_redo(), |ui| {
                    ui.add_sized([44.0, CONTROL], egui::Button::new("Redo"))
                })
                .inner
                .clicked()
            {
                history.redo();
            }
            if ui
                .add_sized([48.0, CONTROL], egui::Button::selectable(*before, "Before"))
                .on_hover_text("Compare with the selected reference")
                .clicked()
            {
                *before = !*before;
            }
            if ui
                .add_enabled_ui(history.can_reset(), |ui| {
                    ui.add_sized([44.0, CONTROL], egui::Button::new("Reset"))
                        .on_hover_text("Reset all adjustments")
                })
                .inner
                .clicked()
            {
                history.reset();
            }
            let response = ui.add_sized([44.0, CONTROL], egui::Button::selectable(fine, "Fine"));
            if response
                .on_hover_text("Adjust sliders in small steps")
                .clicked()
            {
                fine = !fine;
                ui.data_mut(|data| data.insert_temp(fine_id, fine));
            }
            if inline_help {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let response = ui.add_sized([CONTROL, CONTROL], egui::Button::new("?"));
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            "Adjustment help",
                        )
                    });
                    if response.on_hover_text("Adjustment help").clicked() {
                        ui.data_mut(|data| data.insert_temp(help_id, true));
                    }
                });
            }
        });
        if history.save_failed() {
            *active = None;
            return false;
        }
        let mut help = panel.data(|data| data.get_temp::<bool>(help_id).unwrap_or(false));
        panel.separator();
        if *lens == Lens::Color {
            panel.horizontal(|ui| {
                let custom = matches!(history.working().white_balance, WhiteBalance::Custom { .. });
                if ui
                    .add_sized(
                        [85.0, CONTROL],
                        egui::Button::selectable(!custom, "As shot"),
                    )
                    .clicked()
                    && custom
                {
                    history.working_mut().white_balance = WhiteBalance::AsShot;
                }
                if ui
                    .add_sized([85.0, CONTROL], egui::Button::selectable(custom, "Custom"))
                    .clicked()
                    && !custom
                {
                    history.working_mut().white_balance = WhiteBalance::Custom {
                        temperature: as_shot.0,
                        tint: as_shot.1,
                    };
                }
            });
        }
        let controls: &[Knob] = match lens {
            Lens::Light => &Adjustment::LIGHT,
            Lens::Color => &Adjustment::COLOR,
            Lens::Grading | Lens::Detail => &[],
        };
        let mut next = None;
        let current = match *active {
            Some(ActiveControl::Adjustment(kind)) => Some(kind),
            _ => None,
        };
        let mut grade_active = false;
        if help {
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                help = false;
            }
            let mut close = false;
            egui::Window::new("Adjustment help")
                .open(&mut help)
                .collapsible(false)
                .resizable(false)
                .default_width(320.0)
                .show(ui.ctx(), |ui| {
                    ui.label("Drag a slider to adjust. Choose Fine for small slider steps, or tap the number to enter a value.");
                    if *lens == Lens::Grading {
                        ui.label("Choose the tonal band, then drag the wheel to set the hue and saturation. Double-tap the wheel to clear saturation. Fine changes hue and saturation using the sliders below the wheel.");
                    }
                    if *lens == Lens::Color {
                        ui.label("Profile: Camera default uses the camera’s colors and contrast. Monochrome converts to black and white. Linear starts with a flat tone response.");
                    }
                    for kind in controls.iter().chain(if *lens == Lens::Detail { Adjustment::SHARPEN.as_slice() } else { &[] }).chain(if *lens == Lens::Detail { Adjustment::NOISE.as_slice() } else { &[] }) {
                        ui.label(format!("{}: {}", kind.label(), kind.description()));
                    }
                    close = ui.add_sized([70.0, CONTROL], egui::Button::new("Close")).clicked();
                });
            ui.data_mut(|data| data.insert_temp(help_id, help && !close));
        }
        let visible_height = (panel.clip_rect().bottom() - panel.cursor().top()).max(0.0);
        egui::ScrollArea::vertical()
            .max_height(visible_height)
            .auto_shrink([false, false])
            .id_salt(("lens-controls", *lens))
            .show(&mut panel, |ui| {
                let columns = if self.side_by_side { 2 } else { 1 };
                if *lens == Lens::Grading {
                    grade_active = grading::show(
                        ui,
                        &mut history.working_mut().color_grade,
                        fine,
                        self.side_by_side,
                    );
                } else if *lens == Lens::Detail {
                    super::tablet::detail_controls::show(
                        ui,
                        history,
                        &current,
                        fine,
                        columns,
                        &mut next,
                        fine_detail_supported,
                    );
                } else {
                    if *lens == Lens::Color {
                        process.controls(ui, history);
                        if history.save_failed() || process.is_open() {
                            return;
                        }
                    }
                    detail_controls::processing(ui, history.working_mut(), *lens);
                    detail_controls::rows(
                        ui, history, &current, fine, columns, &mut next, controls, as_shot,
                    );
                }
                if !inline_help
                    && ui
                        .add_sized(
                            [ui.available_width(), CONTROL],
                            egui::Button::new("Adjustment help"),
                        )
                        .clicked()
                {
                    ui.data_mut(|data| data.insert_temp(help_id, true));
                }
            });
        *active = if grade_active {
            Some(ActiveControl::Grade)
        } else {
            next.map(ActiveControl::Adjustment)
        };
        if active.is_none() {
            history.commit();
        }
        if previous != *history.working() {
            *before = false;
        }
        compared != *before || previous != *history.working()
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

pub(super) fn dialog(id: &'static str, ctx: &egui::Context) -> egui::Modal {
    let frame = egui::Frame::window(&ctx.global_style())
        .fill(GLASS)
        .stroke(Stroke::new(1.0, RIM))
        .inner_margin(20)
        .corner_radius(22);
    egui::Modal::new(egui::Id::new(id)).frame(frame)
}

pub(super) fn before_status(ui: &Ui, area: Rect, name: &str) {
    let text = if name == "Original" {
        "Before".into()
    } else {
        format!("Before · {name}")
    };
    canvas_status(ui, area, &text);
}

pub(super) fn canvas_status(ui: &Ui, area: Rect, text: &str) {
    let painter = ui.painter();
    let font = FontId::proportional(14.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, INK);
    let rect = Rect::from_min_size(
        area.left_top() + vec2(12.0, 12.0),
        vec2(
            (galley.size().x + 24.0).min((area.width() - 24.0).max(0.0)),
            32.0,
        ),
    );
    glass(painter, rect, 14);
    ui.interact(
        rect,
        ui.id().with(("canvas status", text)),
        egui::Sense::hover(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    painter.with_clip_rect(rect).galley(
        rect.left_center() + vec2(12.0, -galley.size().y * 0.5),
        galley,
        INK,
    );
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

pub(super) fn preparing_crop(ui: &Ui, area: Rect) {
    let rect = Rect::from_center_size(area.center(), vec2(174.0, 44.0));
    glass(ui.painter(), rect, 20);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Preparing crop…",
        FontId::proportional(15.0),
        INK,
    );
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

pub(super) fn paint_glass(painter: &Painter, rect: Rect) {
    glass(painter, rect, 22);
}

pub(super) fn dock_button(
    ui: &Ui,
    rect: Rect,
    label: &str,
    accessible: &str,
    selected: bool,
) -> bool {
    glass(ui.painter(), rect, 22);
    glass_button(ui, rect, label, accessible, selected, false)
}
#[cfg(test)]
#[path = "tablet_navigation_tests.rs"]
mod navigation_tests;
