//! Which photos' files are gone, for the thumbnails.
//!
//! Files come and go while another window is in front: deleted, restored, or on
//! a drive that was unplugged. Files on screen are looked for again whenever
//! Spiteroom's window comes back to the front, on a thread, because an
//! unreachable network folder can take seconds to answer.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use egui::Context;
use rpe_catalog::Asset;

use crate::RpeApp;

pub(crate) const GONE: &str = "File not found";

/// Where to ask for a file, and where answers arrive.
type Worker = (Sender<PathBuf>, Receiver<(PathBuf, bool)>);

#[derive(Default)]
pub(crate) struct Presence {
    found: HashMap<PathBuf, bool>,
    /// Files looked for since the window last came to the front.
    asked: HashSet<PathBuf>,
    focused: bool,
    worker: Option<Worker>,
}

impl Presence {
    /// Whether the file of `asset` is known to be gone. Looks for the file if
    /// the thumbnail is on screen.
    pub(crate) fn gone(&mut self, ctx: &Context, asset: &Asset, on_screen: bool) -> bool {
        if on_screen && !self.asked.contains(&asset.path) {
            self.asked.insert(asset.path.clone());
            let (ask, _) = self.worker.get_or_insert_with(|| worker(ctx));
            let _ = ask.send(asset.path.clone());
        }
        self.found.get(&asset.path).map_or(asset.missing, |f| !f)
    }

    /// Record what was seen. Returns whether a missing file came back.
    fn learn(&mut self, path: &Path, found: bool) -> bool {
        self.found.insert(path.to_owned(), found) == Some(false) && found
    }
}

fn worker(ctx: &Context) -> Worker {
    let (ask, asked) = mpsc::channel::<PathBuf>();
    let (tx, answers) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        for path in asked {
            let found = path.exists();
            if tx.send((path, found)).is_err() {
                return;
            }
            // Tests step frames themselves, as for the thumbnail workers.
            if !cfg!(test) {
                ctx.request_repaint();
            }
        }
    });
    (ask, answers)
}

/// Collect answers, and look again after the window was in the background.
pub(crate) fn pump(app: &mut RpeApp, ctx: &Context) {
    let focused = ctx.input(|i| i.focused);
    let presence = &mut app.thumbs.presence;
    if focused && !std::mem::replace(&mut presence.focused, focused) {
        presence.asked.clear();
        // The cells ask as they are drawn, which was before this.
        ctx.request_repaint();
    }
    presence.focused = focused;
    let answers: Vec<_> = presence
        .worker
        .iter()
        .flat_map(|w| w.1.try_iter())
        .collect();
    for (path, found) in answers {
        observe(app, ctx, &path, found);
    }
}

/// Take note that `path` was or was not there, and render the thumbnail of a
/// file that came back.
pub(crate) fn observe(app: &mut RpeApp, ctx: &Context, path: &Path, found: bool) {
    if app.thumbs.presence.learn(path, found) {
        app.thumbs
            .textures
            .retain(|key, texture| texture.is_some() || key.path() != path);
        crate::ui_versions::thumbs::retry_failed(ctx);
        ctx.request_repaint();
    }
}

/// Mark a picture whose file is gone. The picture still helps to tell which
/// file to look for.
pub(crate) fn badge(ui: &egui::Ui, picture: egui::Rect) {
    let font = egui::FontId::proportional(12.);
    let painter = ui.painter_at(picture);
    let text = painter.layout_no_wrap(GONE.into(), font, egui::Color32::WHITE);
    let size = text.size() + egui::vec2(12., 6.);
    let corner = picture.left_bottom() + egui::vec2(4., -4. - size.y);
    let rect = egui::Rect::from_min_size(corner, size);
    painter.rect_filled(rect, 6, egui::Color32::from_black_alpha(190));
    painter.galley(rect.min + egui::vec2(6., 3.), text, egui::Color32::WHITE);
}

#[cfg(test)]
#[path = "thumb_presence_tests.rs"]
mod tests;
