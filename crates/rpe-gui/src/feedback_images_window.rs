//! The images section of the Send Feedback window, and the large view.

use egui::{
    vec2, Align, Button, Color32, Context, CursorIcon, Image, Layout, Rect, Response, RichText,
    Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};
use rpe_intake::ImageRole;

use super::images::{Images, Picture, Request, Target};
use crate::v2;

const THUMBNAIL: Vec2 = Vec2::new(220., 140.);
const SMALLEST: Vec2 = Vec2::splat(REMOVE + 8.);
/// How wide the round button on each image is.
const REMOVE: f32 = 24.;
/// Follows the inside of the New UI's outline for the keyboard.
const ROUNDING: u8 = 7;

fn name(picture: &Picture, index: usize) -> String {
    let kind = match picture.image.role {
        ImageRole::Screenshot => "Screenshot",
        ImageRole::SupportingImage => "Image",
    };
    format!("{kind} {}", index + 1)
}

fn named(response: &Response, name: &str) {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
}

/// Put the keyboard back where it was, and bring what has it into view.
fn keyboard(images: &mut Images, target: Target, response: &Response) {
    // Only the window's body scrolls. Asked for anywhere else, the scroll
    // would reach whatever the app draws next.
    let scrolls = target != Target::ClosePicture;
    if scrolls && response.gained_focus() {
        response.scroll_to_me(None);
    }
    if let Some((wanted, frames)) = images.focus {
        if wanted == target && response.enabled() {
            response.request_focus();
            if scrolls {
                response.scroll_to_me(None);
            }
            images.focus = frames
                .checked_sub(1)
                .filter(|f| *f > 0)
                .map(|f| (wanted, f));
        }
    }
}

pub(super) fn section(images: &mut Images, ui: &mut Ui) {
    if !images.shown() {
        return;
    }
    ui.add_space(8.);
    ui.label(RichText::new("Images").strong());
    if let Some(limits) = images.limits {
        drop_box(images, limits.max_count, ui);
    }
    if images.busy() {
        ui.weak("Adding…");
    }
    if !images.pictures.is_empty() {
        ui.add_space(4.);
    }
    previews(images, ui);
    if images
        .pictures
        .iter()
        .any(|p| p.image.role == ImageRole::Screenshot)
    {
        ui.label("A screenshot can show photos and names.");
    }
    for error in &images.errors {
        ui.colored_label(ui.visuals().warn_fg_color, error);
    }
}

fn button_width(ui: &Ui, label: &str) -> f32 {
    let galley = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    galley.size().x + ui.spacing().button_padding.x * 2.
}

/// Drop-zone box with centered action buttons and drag-and-drop hint.
fn drop_box(images: &mut Images, max_count: usize, ui: &mut Ui) -> Rect {
    let room = images.room() > 0;
    let dragging = room && images.enlarged.is_none() && crate::file_drop::image_hover(ui.ctx());
    let rounding = v2::rounding(ui.ctx(), 12);
    let fill = if v2::enabled(ui.ctx()) {
        ui.visuals()
            .widgets
            .inactive
            .weak_bg_fill
            .gamma_multiply(0.55)
    } else {
        ui.visuals().faint_bg_color
    };
    let mut focused = false;
    let box_resp = egui::Frame::NONE
        .fill(fill)
        .corner_radius(rounding)
        .inner_margin(egui::Margin::symmetric(12, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if dragging {
                ui.set_invisible();
            }
            ui.vertical_centered(|ui| {
                let take_label = "Take screenshot";
                let choose_label = "Choose images…";
                let row_width = button_width(ui, take_label)
                    + ui.spacing().item_spacing.x
                    + button_width(ui, choose_label);
                let available = ui.available_width();
                let mut buttons = |ui: &mut Ui| {
                    let shot =
                        ui.add_enabled(room, Button::new(take_label))
                            .on_hover_text(concat!(
                                "Takes a picture of ",
                                env!("RPE_BRAND_DISPLAY_NAME"),
                                " without this window or Settings. \
                             The picture can show photos and names."
                            ));
                    keyboard(images, Target::TakeScreenshot, &shot);
                    focused |= shot.has_focus();
                    if shot.clicked() {
                        images.request = Some(Request::Screenshot);
                    }
                    let files = ui
                        .add_enabled(room, Button::new(choose_label))
                        .on_hover_text("Add JPEG or PNG files.");
                    focused |= files.has_focus();
                    if files.gained_focus() {
                        files.scroll_to_me(None);
                    }
                    if files.clicked() {
                        images.request = Some(Request::Files);
                    }
                };
                if row_width <= available {
                    ui.horizontal(|ui| {
                        ui.add_space(((available - row_width) * 0.5).max(0.));
                        buttons(ui);
                    });
                } else {
                    buttons(ui);
                }
                if room {
                    ui.add_space(4.);
                    crate::v2::note(ui, "Or drop JPEG or PNG files here.");
                } else if !images.busy() {
                    // The button that had the keyboard is off: go to the newest image.
                    if let (Some((Target::TakeScreenshot, frames)), Some(last)) =
                        (images.focus, images.pictures.last())
                    {
                        images.focus = Some((Target::Picture(last.id), frames));
                    }
                    ui.add_space(4.);
                    crate::v2::note(ui, format!("You can send up to {}.", count(max_count)));
                }
            });
        });
    let rect = box_resp.response.rect;
    if dragging {
        let visible = rect.intersect(ui.clip_rect());
        if visible.is_positive() {
            crate::file_drop::paint_overlay(
                ui.ctx(),
                egui::Id::new("feedback image drop"),
                visible,
                12,
                "Drop images to attach",
            );
        }
    } else if focused {
        crate::file_drop::paint_focus(ui, rect, rounding);
    }
    rect
}

fn previews(images: &mut Images, ui: &mut Ui) {
    let mut pictures = std::mem::take(&mut images.pictures);
    let mut remove = None;
    let room = vec2(ui.available_width(), THUMBNAIL.y);
    let rows = Layout::left_to_right(Align::Min).with_main_wrap(true);
    ui.allocate_ui_with_layout(room, rows, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(8.);
        for (index, picture) in pictures.iter_mut().enumerate() {
            let name = name(picture, index);
            if thumbnail(images, ui, picture, &name, THUMBNAIL.min(room)) {
                remove = Some(picture.id);
            }
        }
    });
    images.pictures = pictures;
    if let Some(id) = remove {
        images.remove(id);
    }
}

/// The image alone, with a button to remove it in its corner. Returns whether
/// that was pressed.
fn thumbnail(
    images: &mut Images,
    ui: &mut Ui,
    picture: &mut Picture,
    name: &str,
    room: Vec2,
) -> bool {
    let texture = picture.texture(ui.ctx());
    let size = texture.size_vec2();
    let size = size * (room.x / size.x).min(room.y / size.y).min(1.);
    // A very small or narrow image still has to hold the button.
    let (tile, show) = ui.allocate_exact_size(size.max(SMALLEST), Sense::click());
    Image::new(texture)
        .corner_radius(ROUNDING)
        .paint_at(ui, Rect::from_center_size(tile.center(), size));
    named(&show, name);
    let show = show
        .on_hover_text(format!("{name}. Show larger."))
        .on_hover_cursor(CursorIcon::PointingHand);
    keyboard(images, Target::Picture(picture.id), &show);
    if show.clicked() {
        images.enlarged = Some(picture.id);
        images.focus = Some((Target::ClosePicture, 3));
    }

    let corner = tile.right_top() + vec2(-4. - REMOVE, 4.);
    let corner = Rect::from_min_size(corner, Vec2::splat(REMOVE));
    let button = ui.interact(corner, show.id.with("remove"), Sense::click());
    let label = format!("Remove {name}");
    named(&button, &label);
    if button.gained_focus() {
        button.scroll_to_me(None);
    }
    // It sits on a picture of any color, so it brings its own contrast.
    let lit = button.hovered() || button.has_focus();
    let p = ui.painter();
    let (center, arm) = (corner.center(), vec2(3.5, 3.5));
    p.circle(
        center,
        REMOVE / 2. - 1.,
        Color32::from_black_alpha(if lit { 255 } else { 190 }),
        Stroke::new(1., Color32::from_white_alpha(if lit { 255 } else { 150 })),
    );
    for arm in [arm, arm.rot90()] {
        p.line_segment(
            [center - arm, center + arm],
            Stroke::new(1.5, Color32::WHITE),
        );
    }
    // The New UI outlines whatever has the keyboard itself.
    if !v2::enabled(ui.ctx()) {
        let line = Stroke::new(2., ui.visuals().selection.bg_fill);
        if show.has_focus() {
            p.rect_stroke(tile.expand(2.), ROUNDING + 2, line, StrokeKind::Middle);
        }
        if button.has_focus() {
            p.circle_stroke(center, REMOVE / 2. + 1., line);
        }
    }
    button.on_hover_text(label).clicked()
}

/// The chosen picture over the window, as large as fits.
pub(super) fn enlarged(images: &mut Images, ctx: &Context) {
    let Some(id) = images.enlarged else { return };
    let Some(index) = images.pictures.iter().position(|p| p.id == id) else {
        images.enlarged = None;
        return;
    };
    let name = name(&images.pictures[index], index);
    let texture = images.pictures[index].texture(ctx).clone();
    let room = (ctx.content_rect().size() - vec2(80., 130.)).max(vec2(120., 80.));
    let size = texture.size_vec2();
    let size = size * (room.x / size.x).min(room.y / size.y).min(1.);
    let mut close = false;
    let modal = v2::utility_dialog(ctx, "feedback image").show(ctx, |ui| {
        ui.set_width(size.x.max(220.));
        ui.horizontal(|ui| {
            ui.heading(&name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = v2::icon(ui, "Close picture", "close");
                keyboard(images, Target::ClosePicture, &button);
                close = button.clicked();
            });
        });
        ui.add(Image::new(&texture).fit_to_exact_size(size).alt_text(&name));
    });
    if close || modal.should_close() {
        images.enlarged = None;
        images.focus = Some((Target::Picture(id), 3));
        ctx.request_repaint();
    }
}

/// Accept OS file drops onto the feedback window while editing images.
pub(super) fn drop_files(images: &mut Images, ctx: &Context) {
    if images.limits.is_none() {
        return;
    }
    if images.enlarged.is_some() {
        return;
    }
    let drop = crate::file_drop::read(ctx);
    if !drop.paths.is_empty() {
        images.add_files(drop.paths, ctx);
    }
}

/// "1 image" or "4 images".
pub(super) fn count(count: usize) -> String {
    if count == 1 {
        "1 image".into()
    } else {
        format!("{count} images")
    }
}

/// What to say in the sent window when some images did not arrive.
pub(super) fn missing(sent: usize, total: usize) -> Option<String> {
    match total.saturating_sub(sent) {
        0 => None,
        _ if total == 1 => Some("The image didn't arrive.".into()),
        missing => Some(format!("{missing} of {total} images didn't arrive.")),
    }
}

/// What to say about the images of a report that has gone.
pub(super) fn arrival(sent: usize, total: usize) -> String {
    if let Some(problem) = missing(sent, total) {
        return problem;
    }
    if total == 1 {
        "The image was received.".into()
    } else {
        format!("All {total} images were received.")
    }
}

#[test]
fn drag_affordance_replaces_controls_inside_the_images_box() {
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };
    let mut images = Images::default();
    images.limits = Some(rpe_intake::ImageLimits::BUILT_IN);
    let mut h = Harness::new_ui_state(
        |ui, (images, rect)| {
            ui.label("Report description");
            ui.add_space(90.);
            *rect = drop_box(images, 4, ui);
        },
        (images, Rect::NOTHING),
    );
    let before = h.state().1;
    h.get_by_label("Choose images…");
    h.input_mut().hovered_files.push(egui::HoveredFile {
        path: Some("attachment.png".into()),
        ..Default::default()
    });
    h.step();
    assert_eq!(
        h.state().1,
        before,
        "active drag keeps the same target bounds"
    );
    assert!(h
        .get_by_label("Choose images…")
        .accesskit_node()
        .is_disabled());
    assert!(!h.output().shapes.iter().any(|clipped| {
        matches!(&clipped.shape, egui::Shape::Text(shape) if shape.galley.text() == "Choose images…")
    }));
    h.get_by_label("Report description");
    assert!(
        h.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(shape)
            if shape.rect == before && shape.fill == egui::Color32::from_black_alpha(86))
        }),
        "overlay should cover exactly the Images box"
    );
    h.input_mut().hovered_files.clear();
    h.step();
    h.get_by_label("Choose images…");
}
