//! The images section of the Send Feedback window, and the large view.

use egui::{vec2, Button, Context, Image, Response, RichText, Ui, Vec2, WidgetInfo, WidgetType};
use rpe_intake::ImageRole;

use super::images::{Images, Picture, Request, Target};
use crate::v2;

const THUMBNAIL: Vec2 = Vec2::new(220., 140.);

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
        let room = images.room() > 0;
        ui.horizontal_wrapped(|ui| {
            let shot = ui
                .add_enabled(room, Button::new("Add screenshot"))
                .on_hover_text(
                    "Takes a picture of Spiteroom without the feedback window. \
                     It can show photos and names.",
                );
            keyboard(images, Target::AddScreenshot, &shot);
            if shot.clicked() {
                images.request = Some(Request::Screenshot);
            }
            let files = ui
                .add_enabled(room, Button::new("Choose images…"))
                .on_hover_text("Add JPEG or PNG files.");
            if files.gained_focus() {
                files.scroll_to_me(None);
            }
            if files.clicked() {
                images.request = Some(Request::Files);
            }
        });
        if !room && !images.busy() {
            // The button that had the keyboard is off: go to the newest image.
            if let (Some((Target::AddScreenshot, frames)), Some(last)) =
                (images.focus, images.pictures.last())
            {
                images.focus = Some((Target::Picture(last.id), frames));
            }
            ui.weak(format!("You can send up to {}.", count(limits.max_count)));
        }
    }
    if images.busy() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Adding…");
        });
    }
    previews(images, ui);
    if images
        .pictures
        .iter()
        .any(|p| p.image.role == ImageRole::Screenshot)
    {
        ui.weak("A screenshot can show photos and names.");
    }
    for error in &images.errors {
        ui.colored_label(ui.visuals().warn_fg_color, error);
    }
}

fn previews(images: &mut Images, ui: &mut Ui) {
    let mut pictures = std::mem::take(&mut images.pictures);
    let mut remove = None;
    let width = THUMBNAIL.x.min(ui.available_width() - 8.);
    ui.horizontal_wrapped(|ui| {
        for (index, picture) in pictures.iter_mut().enumerate() {
            let name = name(picture, index);
            ui.allocate_ui(vec2(width, THUMBNAIL.y + 32.), |ui| {
                ui.vertical(|ui| {
                    let texture = picture.texture(ui.ctx());
                    let image = Image::new(texture).max_size(vec2(width, THUMBNAIL.y));
                    let show = ui
                        .add(Button::image(image))
                        .on_hover_text(format!("{name}. Show larger."));
                    named(&show, &name);
                    keyboard(images, Target::Picture(picture.id), &show);
                    if show.clicked() {
                        images.enlarged = Some(picture.id);
                        images.focus = Some((Target::ClosePicture, 3));
                    }
                    let button = ui.button("Remove");
                    named(&button, &format!("Remove {name}"));
                    if button.gained_focus() {
                        button.scroll_to_me(None);
                    }
                    if button.clicked() {
                        remove = Some(picture.id);
                    }
                });
            });
        }
    });
    images.pictures = pictures;
    if let Some(id) = remove {
        images.remove(id);
    }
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

/// "1 image" or "4 images".
pub(super) fn count(count: usize) -> String {
    if count == 1 {
        "1 image".into()
    } else {
        format!("{count} images")
    }
}

/// What to say about the images of a report that has gone.
pub(super) fn arrival(sent: usize, total: usize) -> String {
    match total.saturating_sub(sent) {
        0 if total == 1 => "The image was received.".into(),
        0 => format!("All {total} images were received."),
        _ if total == 1 => "The image didn't arrive.".into(),
        missing => format!("{missing} of {total} images didn't arrive."),
    }
}
