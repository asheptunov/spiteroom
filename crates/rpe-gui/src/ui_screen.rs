//! Screen-only Develop color. Local profiles are loaded into memory on a
//! worker. A failed or cancelled replacement keeps the current pairing.
use crate::{develop_preview::set_screen, preview_state::PreviewState, v2};
use egui::{Context, Ui};
use rpe_icc::{Intent, Profile, Transform, MAX_PROFILE_BYTES};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

pub(crate) struct Named {
    pub(crate) label: String,
    pub(crate) profile: Profile,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Clone, Default)]
struct Choice {
    display: Option<Arc<Named>>,
    proof: Option<Arc<Named>>,
    proof_enabled: bool,
    perceptual: bool,
}

type Loaded = Result<(Choice, Option<Transform>), String>;

#[derive(Default)]
pub(crate) struct Screen {
    current: Choice,
    pending: Option<mpsc::Receiver<Loaded>>,
    error: Option<String>,
    manual: bool,
    #[cfg(any(windows, target_os = "macos", test))]
    detect: bool,
}

#[cfg(any(windows, target_os = "macos", test))]
type Lookup = Box<dyn FnOnce() -> Option<(String, Vec<u8>)> + Send>;

#[cfg(any(windows, target_os = "macos", test))]
const NO_DISPLAY_PROFILE: &str =
    "Couldn’t load this display’s profile. Try choosing the file instead.";

enum Change {
    Display(PathBuf),
    #[cfg(any(windows, target_os = "macos", test))]
    Monitor(Lookup),
    Proof(PathBuf),
    Srgb,
    ProofEnabled(bool),
    Perceptual(bool),
    ClearProof,
}

pub(crate) fn profile_error(error: rpe_icc::Error) -> String {
    use rpe_icc::Error;
    match error {
        Error::TooLarge => "Choose an RGB profile of 8 MiB or less.",
        Error::WrongDisplayClass => {
            "Choose a display profile. Use output profiles for soft proofing."
        }
        Error::MissingTable(_) => {
            "This profile can’t use that color mapping. Try another intent or profile."
        }
        _ => "Couldn’t use this file. Choose a valid RGB ICC or ICM profile.",
    }
    .into()
}

pub(crate) fn load(path: PathBuf) -> Result<Arc<Named>, String> {
    let label = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let file = std::fs::File::open(&path).map_err(|_| "Couldn’t open this profile.")?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Choose an ICC or ICM file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Couldn’t read this profile.")?;
    named(label, bytes)
}

fn named(label: String, bytes: Vec<u8>) -> Result<Arc<Named>, String> {
    let profile = Profile::from_bytes(&bytes).map_err(profile_error)?;
    Ok(Arc::new(Named {
        label,
        profile,
        bytes,
    }))
}

impl Choice {
    fn prepare(mut self, change: Change) -> Loaded {
        match change {
            Change::Display(path) => self.display = Some(load(path)?),
            #[cfg(any(windows, target_os = "macos", test))]
            Change::Monitor(read) => {
                let (label, bytes) = read().ok_or(NO_DISPLAY_PROFILE)?;
                self.display = Some(named(label, bytes)?);
            }
            Change::Proof(path) => {
                self.proof = Some(load(path)?);
                self.proof_enabled = true;
            }
            Change::Srgb => self.display = None,
            Change::ProofEnabled(on) => self.proof_enabled = on,
            Change::Perceptual(on) => self.perceptual = on,
            Change::ClearProof => {
                self.proof = None;
                self.proof_enabled = false;
            }
        }
        let display = self.display.as_ref().map(|p| &p.profile);
        let intent = if self.perceptual {
            Intent::Perceptual
        } else {
            Intent::RelativeColorimetric
        };
        // Proofing already includes its display leg. Never stack two transforms.
        let transform = if let Some(proof) = self.proof.as_ref().filter(|_| self.proof_enabled) {
            Some(Transform::proof(&proof.profile, display, intent))
        } else {
            display.map(|p| Transform::display(p, Intent::RelativeColorimetric))
        };
        let transform = transform.transpose().map_err(profile_error)?;
        Ok((self, transform))
    }
}

impl Screen {
    pub(crate) fn proof(&self) -> Option<(Arc<Named>, bool)> {
        Some((self.current.proof.clone()?, self.current.perceptual))
    }

    pub(crate) fn active(&self) -> bool {
        self.current.display.is_some() || self.current.proof_enabled
    }

    pub(crate) fn badge(&self, ui: &Ui, area: egui::Rect) {
        let label = if self.current.proof_enabled {
            "Soft proof"
        } else {
            "Display profile"
        };
        let painter = ui.painter_at(area);
        let galley = painter.layout_no_wrap(
            label.into(),
            egui::FontId::proportional(13.),
            egui::Color32::WHITE,
        );
        let top = area.left_top() + egui::vec2(12., 12.);
        painter.rect_filled(
            egui::Rect::from_min_size(top, galley.size() + egui::vec2(16., 8.)),
            6.,
            egui::Color32::from_black_alpha(185),
        );
        painter.galley(top + egui::vec2(8., 4.), galley, egui::Color32::WHITE);
    }

    /// Resolve the window only on a click, before leaving the UI callback.
    /// Transmit owned data to the existing cancellable worker.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn check_window(&mut self, ctx: &Context, frame: &eframe::Frame) {
        self.detect_if_requested(ctx, || {
            let snapshot = rpe_icc::monitor::Snapshot::capture(frame)?;
            Some(Box::new(move || snapshot.read()))
        });
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn detect_if_requested(&mut self, ctx: &Context, capture: impl FnOnce() -> Option<Lookup>) {
        if !std::mem::take(&mut self.detect) || !self.manual || self.pending.is_some() {
            return;
        }
        if let Some(read) = capture() {
            self.request(ctx, Change::Monitor(read));
        } else {
            self.error = Some(NO_DISPLAY_PROFILE.into());
            ctx.request_repaint();
        }
    }

    fn request(&mut self, ctx: &Context, change: Change) {
        // Preselecting an intent for a future proof must not discard a
        // finished 1:1 preview or rebuild a display-only transform.
        if let Change::Perceptual(value) = change {
            if !self.current.proof_enabled {
                self.current.perceptual = value;
                self.error = None;
                return;
            }
        }
        let choice = self.current.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.error = None;
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = choice.prepare(change);
            if tx.send(result).is_ok() {
                wake.request_repaint();
            }
        });
        ctx.request_repaint();
    }
}

/// Poll even when the controls are collapsed, or the photo is fullscreen.
pub(crate) fn poll(preview: &mut PreviewState, ctx: &Context) {
    let result = match preview.screen.pending.as_ref().map(|r| r.try_recv()) {
        None => return,
        Some(Err(mpsc::TryRecvError::Empty)) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
            return;
        }
        Some(Err(mpsc::TryRecvError::Disconnected)) => Err("Couldn’t prepare this profile.".into()),
        Some(Ok(result)) => result,
    };
    preview.screen.pending = None;
    match result {
        Ok((choice, transform)) => {
            if preview.screen.current.display.is_some() && choice.display.is_none() {
                preview.screen.manual = false;
            }
            preview.screen.current = choice;
            set_screen(preview.preview_mut(), transform.clone());
            set_screen(preview.before_preview_mut(), transform);
        }
        Err(error) => preview.screen.error = Some(error),
    }
    ctx.request_repaint();
}

pub(crate) fn controls(
    preview: &mut PreviewState,
    ui: &mut Ui,
    picker: impl Fn() -> Option<PathBuf>,
) {
    let title = "Display and soft proof";
    let body = |ui: &mut Ui| panel(&mut preview.screen, ui, &picker);
    if v2::enabled(ui.ctx()) {
        v2::section(ui, title, false, body);
    } else {
        ui.collapsing(title, body);
    }
}

fn panel(screen: &mut Screen, ui: &mut Ui, picker: &impl Fn() -> Option<PathBuf>) {
    ui.weak("Preview colors in Develop for this session. Saved edits and exports stay unchanged.");
    if screen.pending.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Preparing profile…");
            if ui
                .add(egui::Button::new("Cancel").stroke((1., ui.visuals().error_fg_color)))
                .clicked()
            {
                screen.pending = None;
            }
        });
        return;
    }
    let choice = &screen.current;
    let mut change = None;
    ui.strong("Display");
    ui.label(
        choice
            .display
            .as_ref()
            .map_or("sRGB (default)", |p| &p.label),
    );
    let help =
        "Use a display profile only if the system doesn’t already manage this window’s colors.";
    ui.weak(help);
    let mut manual = screen.manual;
    if v2::toggle(ui, &mut manual, "Manual display conversion")
        .on_hover_text(help)
        .changed()
    {
        if !manual && choice.display.is_some() {
            change = Some(Change::Srgb);
        } else {
            screen.manual = manual;
        }
    }
    if screen.manual {
        #[cfg(any(windows, target_os = "macos", test))]
        {
            let help =
                "Check again after moving this window to another display or changing its profile.";
            if ui
                .button("Use this display’s profile")
                .on_hover_text(help)
                .clicked()
            {
                screen.detect = true;
            }
            ui.weak(help);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose display profile…").clicked() {
                change = picker().map(Change::Display);
            }
            if choice.display.is_some() && ui.button("Use sRGB").clicked() {
                change = Some(Change::Srgb);
            }
        });
    }
    ui.separator();
    ui.strong("Soft proof");
    let proof_help = "Simulate an RGB output profile on this display.";
    ui.weak(proof_help);
    if let Some(proof) = &choice.proof {
        ui.label(&proof.label);
        let mut enabled = choice.proof_enabled;
        if v2::toggle(ui, &mut enabled, "Show soft proof")
            .on_hover_text(proof_help)
            .changed()
        {
            change = Some(Change::ProofEnabled(enabled));
        }
    } else {
        ui.label("Off");
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Choose proof profile…")
            .on_hover_text(proof_help)
            .clicked()
        {
            change = picker().map(Change::Proof);
        }
        if choice.proof.is_some() && ui.button("Clear proof").clicked() {
            change = Some(Change::ClearProof);
        }
    });
    let perceptual = intent_picker(ui, "Proof intent", choice.perceptual);
    if perceptual != choice.perceptual {
        change = Some(Change::Perceptual(perceptual));
    }
    if let Some(change) = change {
        screen.request(ui.ctx(), change);
    }
    if let Some(error) = &screen.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
        ui.label("The previous preview settings are still active.");
    }
}

pub(crate) fn intent_picker(ui: &mut Ui, title: &str, mut perceptual: bool) -> bool {
    ui.horizontal(|ui| {
        let help = "Choose how the profile maps colors into its available range.";
        let label = ui.label(title).on_hover_text(help);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::v2::dropdown(title)
                .selected_text(if perceptual { "Perceptual" } else { "Relative" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut perceptual, false, "Relative");
                    ui.selectable_value(&mut perceptual, true, "Perceptual");
                })
                .response
                .labelled_by(label.id)
                .on_hover_text(help);
        });
    });
    perceptual
}

#[cfg(test)]
#[path = "ui_screen_tests.rs"]
mod tests;
