//! Optional runtime installation belongs to the application, never to a photo.
//! In particular an unchecked Denoise switch must not swallow the consent click.
use crate::{denoise_gate::DenoiseGate, denoise_preview::DenoiseStatus};
use std::sync::Arc;

pub(crate) fn controls(ui: &mut egui::Ui, gate: &Arc<DenoiseGate>, status: &DenoiseStatus) {
    if let DenoiseStatus::Processing { provider, .. } = status {
        crate::v2::note(ui, format!("Denoising with {provider}"));
    } else if let Some(provider) = gate.last_provider.lock().ok().and_then(|p| p.clone()) {
        crate::v2::note(ui, format!("Last denoise used {provider}"));
    }
    #[cfg(windows)]
    if rpe_ai::rtx_store::eligible() {
        let dir = crate::app_paths::denoise_models_dir();
        let present = rpe_ai::rtx_store::present(&dir);
        runtime::show(ui, gate, present, move |progress, cancel| {
            rpe_ai::rtx_store::download(&dir, progress, cancel)
        });
    }
}

pub(crate) fn setup_if_requested() -> Option<eframe::Result<()>> {
    #[cfg(windows)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--setup-nvidia")
    {
        return Some(setup());
    }
    None
}

/// Interactive MSI finish action. No catalog or photo is opened, and
/// starting the setup window never implies acceptance of NVIDIA's terms.
#[cfg(windows)]
fn setup() -> eframe::Result<()> {
    struct Setup(Arc<DenoiseGate>, bool);
    impl eframe::App for Setup {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                ui.heading("NVIDIA acceleration");
                ui.add_space(8.);
                if self.1 {
                    controls(ui, &self.0, &DenoiseStatus::Off);
                } else {
                    ui.label("NVIDIA acceleration needs an NVIDIA driver and the denoise model.");
                    ui.label("AI Denoise works without NVIDIA acceleration.");
                }
                ui.add_space(8.);
                if ui.button("Close").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([460., 240.])
            .with_min_inner_size([360., 215.]),
        ..Default::default()
    };
    eframe::run_native(
        concat!(env!("RPE_BRAND_DISPLAY_NAME"), " NVIDIA setup"),
        options,
        Box::new(|_| {
            Ok(Box::new(Setup(
                Arc::default(),
                rpe_ai::rtx_store::eligible(),
            )))
        }),
    )
}
#[cfg(any(windows, test))]
pub(crate) use runtime::Install;

#[cfg(any(windows, test))]
mod runtime {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        },
        time::Duration,
    };

    #[derive(Default)]
    pub(crate) struct Install {
        phase: Mutex<Phase>,
        cancel: AtomicBool,
    }

    #[derive(Clone, Default)]
    enum Phase {
        #[default]
        Idle,
        Waiting,
        Downloading(u64, u64),
        Failed(String),
    }

    type Download =
        dyn FnOnce(&mut dyn FnMut(u64, u64), &dyn Fn() -> bool) -> Result<(), String> + Send;

    fn start(gate: Arc<DenoiseGate>, download: Box<Download>) {
        let mut phase = gate.install.phase.lock().unwrap();
        if matches!(*phase, Phase::Waiting | Phase::Downloading(..)) {
            return;
        }
        *phase = Phase::Waiting;
        gate.install.cancel.store(false, Ordering::Release);
        drop(phase);
        std::thread::spawn(move || {
            let state = &gate.install;
            let canceled = || state.cancel.load(Ordering::Acquire);
            // Serialize installation with inference. New model stamps should only
            // become visible to the next job after all files have been verified.
            let permit = loop {
                if canceled() {
                    *state.phase.lock().unwrap() = Phase::Idle;
                    return;
                }
                if let Some(p) = crate::denoise_job::Permit::try_acquire(&gate) {
                    break p;
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            if let Ok(mut session) = gate.session.lock() {
                session.discard(false);
            }
            let mut progress =
                |done, total| *state.phase.lock().unwrap() = Phase::Downloading(done, total);
            let result = download(&mut progress, &canceled);
            *state.phase.lock().unwrap() = match result {
                Err(reason) if !canceled() => Phase::Failed(reason),
                _ => Phase::Idle,
            };
            drop(permit);
        });
    }

    pub(super) fn show(
        ui: &mut egui::Ui,
        gate: &Arc<DenoiseGate>,
        present: bool,
        download: impl FnOnce(&mut dyn FnMut(u64, u64), &dyn Fn() -> bool) -> Result<(), String>
            + Send
            + 'static,
    ) {
        let state = &gate.install;
        let phase = state.phase.lock().unwrap().clone();
        match phase {
            Phase::Waiting | Phase::Downloading(..) => {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                if let Phase::Downloading(done, total) = phase {
                    ui.label("Downloading NVIDIA acceleration");
                    crate::denoise_preview::progress(ui, done, total, "MB", 1_000_000.);
                } else {
                    ui.label("Preparing NVIDIA acceleration download");
                }
                if state.cancel.load(Ordering::Acquire) {
                    ui.label("Canceling download");
                } else if crate::tasks::cancel_button(ui, "Cancel download") {
                    state.cancel.store(true, Ordering::Release);
                }
                return;
            }
            Phase::Failed(reason) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Could not install NVIDIA acceleration.",
                );
                ui.collapsing("Download details", |ui| ui.label(reason));
            }
            Phase::Idle if present => {
                crate::v2::note(ui, "NVIDIA acceleration installed");
                return;
            }
            Phase::Idle => {}
        }
        crate::v2::note(
            ui,
            "Download the optional NVIDIA runtime (120 MB) to speed up noise reduction.",
        );
        ui.hyperlink_to(
            "NVIDIA runtime terms",
            "https://docs.nvidia.com/deeplearning/tensorrt-rtx/latest/reference/sla.html",
        );
        if ui
            .button("Agree and download NVIDIA acceleration")
            .clicked()
        {
            start(gate.clone(), Box::new(download));
            ui.ctx().request_repaint();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use egui_kittest::{kittest::Queryable, Harness};
        use std::sync::mpsc;

        #[test]
        fn denoise_acceleration_starts_without_a_photo_and_can_be_canceled() {
            for gallery in [false, true] {
                let gate = Arc::new(DenoiseGate::default());
                let (events, rx) = mpsc::channel();
                let mut h = Harness::new_ui_state(
                    move |ui, gate: &mut Arc<DenoiseGate>| {
                        let events = events.clone();
                        show(ui, gate, false, move |progress, stop| {
                            progress(3_000_000, 120_000_000);
                            events.send(false).unwrap();
                            let start = std::time::Instant::now();
                            while !stop() && start.elapsed() < Duration::from_secs(10) {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            events.send(stop()).unwrap();
                            Err("cancel".to_owned())
                        });
                    },
                    gate,
                );
                crate::v2::enable(&h.ctx, gallery);
                h.set_size(egui::vec2(355., 300.));
                h.run_steps(6);
                let button = h.get_by_label("Agree and download NVIDIA acceleration");
                if gallery {
                    button.focus();
                    h.run_steps(6);
                    h.key_press(egui::Key::Enter);
                } else {
                    button.click();
                }
                h.run_steps(6);
                assert!(!rx.recv_timeout(Duration::from_secs(3)).unwrap());
                h.run_steps(6);
                h.get_by_label("Downloading NVIDIA acceleration");
                h.get_by_label("Cancel download").click();
                h.run_steps(6);
                assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap());
            }
        }

        #[test]
        fn denoise_setup_never_downloads_on_open_or_reprompts_an_installed_user() {
            let mut h = Harness::new_ui_state(
                |ui, present: &mut bool| {
                    show(ui, &Arc::default(), *present, |_, _| unreachable!());
                },
                false,
            );
            h.run_steps(6);
            h.get_by_label("Agree and download NVIDIA acceleration");
            *h.state_mut() = true;
            h.run_steps(6);
            h.get_by_label("NVIDIA acceleration installed");
            assert!(h
                .query_by_label("Agree and download NVIDIA acceleration")
                .is_none());
        }
        #[test]
        fn denoise_acceleration_failure_reports_a_reason_and_offers_retry() {
            let gate = Arc::new(DenoiseGate::default());
            *gate.install.phase.lock().unwrap() = Phase::Failed("network offline".into());
            let mut h = Harness::new_ui_state(
                |ui, gate: &mut Arc<DenoiseGate>| {
                    show(ui, gate, false, |_, _| unreachable!());
                },
                gate,
            );
            h.run_steps(6);
            h.get_by_label("Could not install NVIDIA acceleration.");
            h.get_by_label("Agree and download NVIDIA acceleration");
            h.get_by_label("Download details").click();
            h.run_steps(6);
            h.get_by_label("network offline");
        }
    }
}
