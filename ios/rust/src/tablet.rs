use eframe::egui::{
    self, pos2, vec2, Align, Color32, FontId, Layout, Painter, Rect, RichText, Stroke, StrokeKind,
    Ui, UiBuilder,
};

use super::{
    develop_navigation::{Direction, Navigation},
    edit_history::EditHistory,
    photo::DetailState,
    viewport::Zoom,
};
pub(super) use rpe_core::develop::controls::Adjustment as Knob;
use rpe_core::{develop::controls::Adjustment, WhiteBalance};

#[path = "tablet_controls.rs"]
pub(super) mod controls;
use controls::{adjustment, glass_button};
#[path = "tablet_detail_controls.rs"]
mod detail_controls;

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

#[derive(Clone, Copy, Default, PartialEq, Hash)]
pub(super) enum Lens {
    #[default]
    Light,
    Color,
    Detail,
}

pub(super) enum HeaderAction {
    Back,
    Export,
    Fit,
    Actual,
    ToggleAdjustments,
    ToggleMasking,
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
        masking: bool,
        can_export: bool,
        crop_active: bool,
    ) -> Option<HeaderAction> {
        let bar = self.header;
        let compact = bar.width() < 660.0;
        let stacked = bar.height() > 54.0;
        let controls_y = if stacked {
            bar.bottom() - CONTROL
        } else {
            bar.center().y - CONTROL * 0.5
        };
        let narrow = bar.width() < 336.0;
        let gap = if narrow { 4.0 } else { 8.0 };
        let lens_size = if compact { CONTROL } else { 101.0 };
        let mask_size = if compact { CONTROL } else { 90.0 };
        let mask_lens = Rect::from_min_size(
            pos2(bar.right() - mask_size, controls_y),
            vec2(mask_size, CONTROL),
        );
        let zoom_size = if narrow {
            88.0
        } else if compact {
            100.0
        } else {
            120.0
        };
        let crop_size = if narrow {
            CONTROL
        } else if compact {
            52.0
        } else {
            76.0
        };
        let crop_lens = Rect::from_min_size(
            pos2(mask_lens.left() - gap - crop_size, controls_y),
            vec2(crop_size, CONTROL),
        );
        let lens = Rect::from_min_size(
            pos2(crop_lens.left() - gap - lens_size, controls_y),
            vec2(lens_size, CONTROL),
        );
        let export_width = if narrow {
            CONTROL
        } else if compact {
            52.0
        } else {
            78.0
        };
        let export = Rect::from_min_size(
            pos2(lens.left() - gap - export_width, lens.top()),
            vec2(export_width, CONTROL),
        );
        let selector = Rect::from_min_size(
            pos2(export.left() - gap - zoom_size, lens.top()),
            vec2(zoom_size, CONTROL),
        );
        let back_width = if can_go_back { 86.0 } else { 0.0 };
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
                vec2(78.0, CONTROL),
            );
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
        ui.add_enabled_ui(can_export, |ui| {
            glass(ui.painter(), export, 22);
            if glass_button(
                ui,
                export,
                "Export",
                "Export edited photo as JPEG",
                false,
                false,
            ) {
                action = Some(HeaderAction::Export);
            }
        });
        ui.add_enabled_ui(size.is_some(), |ui| {
            if ui
                .add_enabled_ui(!crop_active, |ui| {
                    glass_button(
                        ui,
                        lens,
                        if compact { "" } else { "Adjust" },
                        "Adjust",
                        self.panel.is_some() && !crop_active && !masking,
                        true,
                    )
                })
                .inner
            {
                action = Some(HeaderAction::ToggleAdjustments);
            }
            glass(ui.painter(), crop_lens, 22);
            if glass_button(
                ui,
                crop_lens,
                "Crop",
                "Crop and straighten",
                crop_active,
                false,
            ) {
                action = Some(HeaderAction::ToggleCrop);
            }
            glass(ui.painter(), mask_lens, 22);
            if ui
                .add_enabled_ui(!crop_active, |ui| {
                    glass_button(
                        ui,
                        mask_lens,
                        if compact { "◉" } else { "Masking" },
                        "Masking",
                        self.panel.is_some() && masking,
                        false,
                    )
                })
                .inner
            {
                action = Some(HeaderAction::ToggleMasking);
            }
        });
        action
    }
}

impl LightPanel {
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
        active: &mut Option<Knob>,
        lens: &mut Lens,
        before: &mut bool,
        as_shot: (f32, f32),
        fine_detail_supported: bool,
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
            for (candidate, label) in [
                (Lens::Light, "Light"),
                (Lens::Color, "Color"),
                (Lens::Detail, "Detail"),
            ] {
                if ui
                    .add_sized(
                        [55.0, CONTROL],
                        egui::Button::selectable(*lens == candidate, label),
                    )
                    .clicked()
                {
                    *lens = candidate;
                }
            }
            let response = ui.add_sized([44.0, CONTROL], egui::Button::selectable(fine, "Fine"));
            if response.on_hover_text("Adjust in small steps").clicked() {
                fine = !fine;
                ui.data_mut(|data| data.insert_temp(fine_id, fine));
            }
        });
        let help_id = panel.id().with("adjustment-help");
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
                .on_hover_text("Compare with the imported photo")
                .clicked()
            {
                *before = !*before;
            }
            if ui
                .add_enabled_ui(history.working() != history.initial(), |ui| {
                    ui.add_sized([44.0, CONTROL], egui::Button::new("Reset"))
                        .on_hover_text("Reset all adjustments")
                })
                .inner
                .clicked()
            {
                history.reset();
            }
            let help = ui.add_sized([CONTROL, CONTROL], egui::Button::new("?"));
            help.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    "Adjustment help",
                )
            });
            if help.on_hover_text("Adjustment help").clicked() {
                let visible = ui.data(|data| data.get_temp::<bool>(help_id).unwrap_or(false));
                ui.data_mut(|data| data.insert_temp(help_id, !visible));
            }
        });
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
            Lens::Detail => &[],
        };
        let mut next = None;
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
                    ui.label("Drag a slider to adjust. Choose Fine for small steps, or tap the number to enter a value.");
                    for kind in controls.iter().chain(if *lens == Lens::Detail { Adjustment::SHARPEN.as_slice() } else { &[] }).chain(if *lens == Lens::Detail { Adjustment::NOISE.as_slice() } else { &[] }) {
                        ui.label(format!("{}: {}", kind.label(), kind.description()));
                    }
                    close = ui.add_sized([70.0, CONTROL], egui::Button::new("Close")).clicked();
                });
            ui.data_mut(|data| data.insert_temp(help_id, help && !close));
        }
        egui::ScrollArea::vertical()
            .id_salt(("lens-controls", *lens))
            .show(&mut panel, |ui| {
                let columns = if self.side_by_side { 2 } else { 1 };
                if *lens == Lens::Detail {
                    super::tablet::detail_controls::show(
                        ui,
                        history,
                        active,
                        fine,
                        columns,
                        &mut next,
                        fine_detail_supported,
                    );
                    return;
                }
                detail_controls::processing(ui, history.working_mut(), *lens);
                detail_controls::rows(
                    ui, history, active, fine, columns, &mut next, controls, as_shot,
                );
            });
        *active = next;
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

pub(super) fn before_status(ui: &Ui, area: Rect) {
    let painter = ui.painter();
    let rect = Rect::from_min_size(area.left_top() + vec2(12.0, 12.0), vec2(74.0, 32.0));
    glass(painter, rect, 14);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Before",
        FontId::proportional(14.0),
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
