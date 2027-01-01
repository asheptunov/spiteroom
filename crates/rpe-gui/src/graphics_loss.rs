//! What happens when the graphics device goes away, as after a driver update or
//! a driver fault (#621).
//!
//! wgpu cannot revive a lost device, eframe keeps drawing with it, and egui then
//! panics. So the window closes, any unfinished edit is saved on the way out,
//! and a new process opens the same catalog. A second loss soon after that shows
//! a message instead, so a broken driver cannot cause an endless loop.

use std::{
    ffi::OsString,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex, PoisonError,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::{egui, wgpu::DeviceLostReason};

use crate::{logging, RpeApp, RpeAppState};

/// This process has one window and so one device. Once lost, it stays lost.
static LOST: AtomicBool = AtomicBool::new(false);
/// How to open the same catalog again, left by the window as it closes.
static REOPEN: Mutex<Vec<OsString>> = Mutex::new(Vec::new());

/// Set on the process that replaces this one: when it started, in Unix seconds.
const REOPENED_AT: &str = "RPE_GRAPHICS_REOPENED_AT";
/// Worded as a problem, so that `notices` shows it at startup.
const REOPENED: &str = concat!(
    "The graphics driver failed, so ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    " reopened."
);
/// Another loss within this long means that reopening does not help.
const SETTLED_SECONDS: u64 = 60;

pub(crate) fn lost() -> bool {
    LOST.load(SeqCst)
}

/// Run the window, and replace this process if the graphics device was lost.
pub(crate) fn run(
    options: eframe::NativeOptions,
    finish_session: impl FnOnce(),
    create: impl FnOnce(&eframe::CreationContext<'_>) -> RpeAppState,
) -> eframe::Result<()> {
    let mut created = false;
    let result = catch_unwind(AssertUnwindSafe(|| {
        eframe::run_native(
            crate::branding::APP_NAME,
            options,
            Box::new(|cc| {
                created = true;
                let name = super::name(cc.wgpu_render_state.as_ref(), cc.gl.as_deref());
                logging::log_line(format!("graphics: {name}"));
                Ok(Box::new(Window::new(create(cc), &LOST, &REOPEN)))
            }),
        )
    }));
    // A returned event loop or managed graphics recovery is a known exit.
    // Release the session lock before we can spawn the replacement process.
    if result.is_ok() || lost() {
        finish_session();
    }
    if lost() {
        let args = REOPEN.lock().unwrap_or_else(PoisonError::into_inner);
        if !may_reopen(reopened_at(), now()) || !reopen(&args, false) {
            give_up();
        }
        return Ok(());
    }
    // A device can pass the capability checks and still fail to open. Give
    // the user one software-preview launch to change the saved preference.
    if !created && reopened_at().is_none() {
        if let Ok(Err(eframe::Error::Wgpu(error))) = &result {
            logging::log_line(format!("could not open the graphics device: {error}"));
            if reopen(&std::env::args_os().skip(1).collect::<Vec<_>>(), true) {
                return Ok(());
            }
        }
    }
    result.unwrap_or_else(|panic| resume_unwind(panic))
}

/// Say why the window came back.
pub(crate) fn greet(app: &mut RpeApp) {
    if reopened_at().is_some() {
        app.status = REOPENED.into();
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

pub(super) fn reopened_at() -> Option<u64> {
    std::env::var(REOPENED_AT).ok()?.parse().ok()
}

fn may_reopen(reopened_at: Option<u64>, now: u64) -> bool {
    reopened_at.is_none_or(|at| now.saturating_sub(at) >= SETTLED_SECONDS)
}

fn reopen(args: &[OsString], compatibility: bool) -> bool {
    let started = std::env::current_exe().and_then(|exe| {
        let mut command = Command::new(exe);
        if compatibility {
            command.env("RPE_GLOW", "1");
        }
        command
            .args(args)
            .env(REOPENED_AT, now().to_string())
            .spawn()
    });
    match started {
        Ok(_) => {
            logging::log_line("reopening after losing the graphics device");
            true
        }
        Err(error) => {
            logging::log(
                logging::Level::Error,
                format!("could not reopen after losing the graphics device: {error}"),
            );
            false
        }
    }
}

fn give_up() {
    logging::log(
        logging::Level::Error,
        "closed after losing the graphics device; not reopening",
    );
    // Linux builds have no native dialogs (see Cargo.toml).
    #[cfg(not(target_os = "linux"))]
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(crate::branding::APP_NAME)
        .set_description(concat!(
            env!("RPE_BRAND_DISPLAY_NAME"),
            " closed because the graphics driver failed.\n\n\
             Restart your computer, then open ",
            env!("RPE_BRAND_DISPLAY_NAME"),
            " again. If this keeps \
             happening, update the graphics driver."
        ))
        .show();
}

/// The app's window. It outlives a panic in the drawing code just long enough
/// to save.
struct Window {
    state: RpeAppState,
    lost: &'static AtomicBool,
    reopen: &'static Mutex<Vec<OsString>>,
    watching: bool,
    gallery: bool,
    #[cfg(windows)]
    touchpad: crate::ui_preview::scroll_gesture::touchpad::Feed,
}

impl Window {
    fn new(
        state: RpeAppState,
        lost: &'static AtomicBool,
        reopen: &'static Mutex<Vec<OsString>>,
    ) -> Self {
        Self {
            state,
            lost,
            reopen,
            watching: false,
            gallery: false,
            #[cfg(windows)]
            touchpad: Default::default(),
        }
    }

    fn watch(&mut self, frame: &eframe::Frame) {
        if self.watching {
            return;
        }
        if let Some(state) = frame.wgpu_render_state() {
            self.watching = true;
            let lost = self.lost;
            state.device.set_device_lost_callback(move |reason, text| {
                // `Destroyed` is an ordinary shutdown.
                if reason == DeviceLostReason::Unknown {
                    lost.store(true, SeqCst);
                    logging::log(
                        logging::Level::Error,
                        format!("the graphics device was lost: {text}"),
                    );
                }
            });
        }
    }

    fn reopen_args(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        if let RpeAppState::Open(app) = &self.state {
            args.extend(app.session.catalog.path().map(|path| path.into()));
        }
        if self.gallery {
            args.push("--v2".into());
        }
        args
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if !self.lost.load(SeqCst) {
            return;
        }
        *self.reopen.lock().unwrap_or_else(PoisonError::into_inner) = self.reopen_args();
        // A second panic while unwinding from the first would end the process.
        let saved = catch_unwind(AssertUnwindSafe(|| {
            if let RpeAppState::Open(app) = &mut self.state {
                app.commit_edit();
            }
        }));
        if saved.is_err() {
            logging::log(
                logging::Level::Error,
                "could not save the last edit after losing the graphics device",
            );
        }
    }
}

impl eframe::App for Window {
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.state.on_exit(gl);
    }

    #[cfg(any(windows, feature = "stress-harness"))]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(windows)]
        self.touchpad.input(ctx, raw);
        #[cfg(feature = "stress-harness")]
        self.state.raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.lost.load(SeqCst) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.watch(frame);
        self.gallery = crate::v2::enabled(ui.ctx());
        self.state.ui(ui, frame);
        #[cfg(windows)]
        self.touchpad.finish(ui.ctx(), frame);
    }
}

#[cfg(test)]
#[path = "graphics_loss_tests.rs"]
mod tests;
