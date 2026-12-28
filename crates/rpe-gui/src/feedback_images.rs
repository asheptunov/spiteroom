//! The images of a draft: asking whether the server takes them, taking a
//! screenshot, and getting chosen files ready off the UI thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use egui::{ColorImage, Context, Event, TextureHandle, TextureOptions, UserData, ViewportCommand};
use rpe_intake::{
    prepare_image, ImageLimits, ImageRole, ImageSource, ImageTransport, PrepareError, PreparedImage,
};

use super::{images_window, worker};

/// The longest edge of a preview. Every GPU holds a texture this large.
const PREVIEW_EDGE: u32 = 2048;
/// How long to wait for a screenshot before the window comes back.
const SCREENSHOT_SECONDS: f64 = 2.0;
/// How long the window is left out before the picture is asked for. The New UI
/// fades closed windows out for 0.11 seconds and Settings for 0.2.
const HIDDEN_SECONDS: f64 = 0.35;
/// The fades only start with a frame that leaves the window out.
const HIDDEN_FRAMES: u32 = 2;
/// Far more than any photo or screenshot. Larger files are not read.
const LARGEST_FILE: u64 = 128 * 1024 * 1024;
const NO_SCREENSHOT: &str = "Couldn't take a screenshot. Try again.";

/// One attached image: what will be sent, and its preview.
pub(super) struct Picture {
    /// Set once attached. Stays the same while others come and go.
    pub id: u64,
    pub image: PreparedImage,
    pixels: Arc<ColorImage>,
    texture: Option<TextureHandle>,
}

impl Picture {
    /// Decodes the bytes that will be sent. Belongs on a worker thread.
    pub(super) fn new(image: PreparedImage) -> Option<Self> {
        let mut decoded = image::load_from_memory(&image.bytes).ok()?;
        if decoded.width().max(decoded.height()) > PREVIEW_EDGE {
            decoded = decoded.thumbnail(PREVIEW_EDGE, PREVIEW_EDGE);
        }
        let rgba = decoded.into_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        Some(Self {
            id: 0,
            image,
            pixels: Arc::new(ColorImage::from_rgba_unmultiplied(size, &rgba)),
            texture: None,
        })
    }

    pub(super) fn texture(&mut self, ctx: &Context) -> &TextureHandle {
        let pixels = &self.pixels;
        let name = format!("feedback image {}", self.id);
        self.texture.get_or_insert_with(|| {
            let options = TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..TextureOptions::LINEAR
            };
            ctx.load_texture(name, pixels.clone(), options)
        })
    }
}

/// What a button in the images section asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Screenshot,
    Files,
}

/// Where the keyboard goes back to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    TakeScreenshot,
    Picture(u64),
    ClosePicture,
}

/// The tag on our screenshot request, so no other reply is mistaken for it.
#[derive(PartialEq, Eq)]
struct ShotTag(u64);

struct Capture {
    tag: u64,
    /// Frames drawn without the window.
    hidden: u32,
    since: f64,
    /// When the picture was asked for.
    asked: Option<f64>,
}

type Prepared = Vec<Result<Picture, String>>;

#[derive(Default)]
pub(super) struct Images {
    pub pictures: Vec<Picture>,
    /// `None` until the server says it takes images.
    pub limits: Option<ImageLimits>,
    /// The server has been asked since the window opened.
    asked: bool,
    asking: Option<Receiver<Option<ImageLimits>>>,
    /// Images being got ready, and how many each batch holds.
    adding: Vec<(usize, Receiver<Prepared>)>,
    /// Why something could not be added.
    pub errors: Vec<String>,
    capture: Option<Capture>,
    /// The picture shown large.
    pub enlarged: Option<u64>,
    /// Where to put the keyboard, and for how many more frames to try.
    pub focus: Option<(Target, u8)>,
    next: u64,
    pub request: Option<Request>,
    /// The report has arrived and some images have not.
    pub text_arrived: bool,
    /// How many images arrived, said once the report has gone.
    pub news: Option<String>,
    /// Stands in for the file dialog.
    #[cfg(test)]
    pub picked: Vec<PathBuf>,
}

impl Images {
    /// Whether the window says anything about images.
    pub(super) fn shown(&self) -> bool {
        self.limits.is_some() || !self.pictures.is_empty()
    }

    fn max_count(&self) -> usize {
        self.limits.unwrap_or(ImageLimits::BUILT_IN).max_count
    }

    fn pending(&self) -> usize {
        self.adding.iter().map(|(count, _)| count).sum::<usize>()
            + usize::from(self.capture.is_some())
    }

    pub(super) fn busy(&self) -> bool {
        self.pending() > 0
    }

    pub(super) fn room(&self) -> usize {
        self.max_count()
            .saturating_sub(self.pictures.len() + self.pending())
    }

    /// Ask the server once each time the window opens.
    pub(super) fn ask(&mut self, endpoint: &str, ctx: &Context) {
        if std::mem::replace(&mut self.asked, true) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (endpoint, ctx) = (endpoint.to_owned(), ctx.clone());
        worker::guard(&endpoint);
        thread::spawn(move || {
            let transport = worker::transport(endpoint, worker::TEXT_TIMEOUT).ok();
            let _ = sender.send(transport.and_then(|t| t.image_limits()));
            ctx.request_repaint();
        });
        self.asking = Some(receiver);
    }

    /// The window closed. The next opening asks again.
    pub(super) fn closed(&mut self) {
        self.asked = false;
        self.asking = None;
        self.limits = None;
        self.enlarged = None;
        self.errors.clear();
        self.focus = None;
        self.request = None;
    }

    /// Take in what the background work has finished.
    pub(super) fn poll(&mut self) {
        if let Some(limits) = self.asking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.limits = limits;
            self.asking = None;
        }
        let mut done = Vec::new();
        self.adding
            .retain(|(_, receiver)| match receiver.try_recv() {
                Ok(prepared) => {
                    done.extend(prepared);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for prepared in done {
            match prepared {
                Ok(picture) => self.attach(picture),
                Err(error) if !self.errors.contains(&error) => self.errors.push(error),
                Err(_) => {}
            }
        }
    }

    fn attach(&mut self, mut picture: Picture) {
        self.next += 1;
        picture.id = self.next;
        self.pictures.push(picture);
    }

    /// Replace the pictures with those of a report that came back.
    pub(super) fn take_back(&mut self, pictures: Vec<Picture>) {
        self.pictures.clear();
        pictures.into_iter().for_each(|p| self.attach(p));
    }

    pub(super) fn remove(&mut self, id: u64) {
        self.pictures.retain(|p| p.id != id);
        self.errors.clear();
        self.focus = Some((Target::TakeScreenshot, 3));
    }

    /// What goes with the report.
    pub(super) fn prepared(&self) -> Vec<PreparedImage> {
        self.pictures.iter().map(|p| p.image.clone()).collect()
    }

    /// Do what a button asked for, once the window has been drawn.
    pub(super) fn answer(&mut self, ctx: &Context) {
        let Some(request) = self.request.take() else {
            return;
        };
        self.errors.clear();
        match request {
            Request::Screenshot => {
                self.next += 1;
                self.capture = Some(Capture {
                    tag: self.next,
                    hidden: 0,
                    since: ctx.input(|i| i.time),
                    asked: None,
                });
            }
            Request::Files => {
                let files = self.choose();
                self.add_files(files, ctx);
            }
        }
        ctx.request_repaint();
    }

    fn choose(&mut self) -> Vec<PathBuf> {
        #[cfg(test)]
        return std::mem::take(&mut self.picked);
        #[cfg(not(test))]
        crate::platform::pick_images()
    }

    fn add_files(&mut self, mut files: Vec<PathBuf>, ctx: &Context) {
        let room = self.room();
        if files.len() > room {
            let max = self.max_count();
            self.errors.push(format!(
                "You can send up to {}. Some weren't added.",
                images_window::count(max)
            ));
            files.truncate(room);
        }
        let Some(limits) = self.limits else { return };
        if files.is_empty() {
            return;
        }
        let several = files.len() > 1;
        self.prepare(files.len(), ctx, move || {
            files
                .iter()
                .map(|path| {
                    read(path, &limits).map_err(|error| match path.file_name() {
                        Some(name) if several => {
                            format!("{}: {error}", name.to_string_lossy())
                        }
                        _ => error.to_owned(),
                    })
                })
                .collect()
        });
    }

    fn prepare(
        &mut self,
        count: usize,
        ctx: &Context,
        work: impl FnOnce() -> Prepared + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
        self.adding.push((count, receiver));
    }

    /// A picture is being taken, so nothing in front of the app is drawn.
    pub(super) fn hiding(&self) -> bool {
        self.capture.is_some()
    }

    /// Carry a screenshot along. True while the window must not be drawn.
    pub(super) fn capturing(&mut self, ctx: &Context) -> bool {
        let Some(capture) = &mut self.capture else {
            return false;
        };
        let ours = ShotTag(capture.tag);
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                Event::Screenshot {
                    user_data, image, ..
                } if user_data.data.as_ref().and_then(|d| d.downcast_ref()) == Some(&ours) => {
                    Some(image.clone())
                }
                _ => None,
            })
        });
        let now = ctx.input(|i| i.time);
        let late = capture.asked.is_some_and(|t| now - t > SCREENSHOT_SECONDS);
        if shot.is_none() && !late {
            capture.hidden += 1;
            let gone = capture.hidden >= HIDDEN_FRAMES && now - capture.since >= HIDDEN_SECONDS;
            if gone && capture.asked.is_none() {
                capture.asked = Some(now);
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::new(ours)));
            }
            ctx.request_repaint();
            return true;
        }
        self.capture = None;
        self.focus = Some((Target::TakeScreenshot, 3));
        match (shot, self.limits) {
            (Some(shot), Some(limits)) => {
                self.prepare(1, ctx, move || vec![screenshot(&shot, &limits)]);
            }
            _ => self.errors.push(NO_SCREENSHOT.into()),
        }
        ctx.request_repaint();
        false
    }
}

fn explain(error: PrepareError) -> &'static str {
    match error {
        PrepareError::Unsupported => "This file isn't a JPEG or PNG image.",
        PrepareError::TooLarge => "This image is too large to open.",
        PrepareError::Unreadable(_) => "This image couldn't be read.",
        PrepareError::CannotShrink => "This image couldn't be made small enough to send.",
    }
}

fn read(path: &Path, limits: &ImageLimits) -> Result<Picture, &'static str> {
    const UNREADABLE: &str = "This file couldn't be opened.";
    let data = std::fs::metadata(path).map_err(|_| UNREADABLE)?;
    if data.len() > LARGEST_FILE {
        return Err(explain(PrepareError::TooLarge));
    }
    let bytes = std::fs::read(path).map_err(|_| UNREADABLE)?;
    let jpeg_or_png = bytes.starts_with(&[0xff, 0xd8, 0xff]) || bytes.starts_with(b"\x89PNG");
    if !jpeg_or_png {
        return Err(explain(PrepareError::Unsupported));
    }
    finish(
        ImageSource::File(&bytes),
        ImageRole::SupportingImage,
        limits,
    )
}

fn screenshot(shot: &ColorImage, limits: &ImageLimits) -> Result<Picture, String> {
    // What is on screen is opaque, whatever the frame buffer's alpha says.
    let pixels: Vec<u8> = shot
        .pixels
        .iter()
        .flat_map(|p| [p.r(), p.g(), p.b(), 255])
        .collect();
    let source = ImageSource::Rgba {
        width: shot.width() as u32,
        height: shot.height() as u32,
        pixels: &pixels,
    };
    finish(source, ImageRole::Screenshot, limits).map_err(|_| NO_SCREENSHOT.to_owned())
}

fn finish(
    source: ImageSource<'_>,
    role: ImageRole,
    limits: &ImageLimits,
) -> Result<Picture, &'static str> {
    let mut image = prepare_image(source, limits).map_err(explain)?;
    image.role = role;
    Picture::new(image).ok_or(explain(PrepareError::Unreadable(String::new())))
}
