//! Only a newly chosen file may offer another intent. Keep the complete
//! conversion until the user decides, without reopening a mutable file.
use super::{load, profile_error, v2, Change, Choice, Conversion, Loaded};
#[cfg(any(windows, target_os = "macos", test))]
use super::{named, NO_DISPLAY_PROFILE};
use egui::Ui;
use rpe_icc::{Error, Intent, Transform};

pub(crate) enum Prepared<T> {
    Ready(T),
    Ask(Alternative<T>),
}

pub(crate) struct Alternative<T> {
    label: String,
    perceptual: bool,
    value: T,
}

pub(crate) fn intent(perceptual: bool) -> Intent {
    if perceptual {
        Intent::Perceptual
    } else {
        Intent::RelativeColorimetric
    }
}

pub(crate) fn choose<T>(
    label: &str,
    perceptual: bool,
    build: impl Fn(bool) -> Result<T, Error>,
) -> Result<Prepared<T>, String> {
    match build(perceptual) {
        Ok(value) => Ok(Prepared::Ready(value)),
        Err(Error::MissingTable("B2A0" | "B2A1")) => {
            // The display leg or reverse table may also be missing. Only
            // offer a fully working transform, including proof simulation.
            let value = build(!perceptual).map_err(|_| {
                "Choose an RGB profile that supports Relative or Perceptual intent."
            })?;
            Ok(Prepared::Ask(Alternative {
                label: label.to_owned(),
                perceptual: !perceptual,
                value,
            }))
        }
        Err(error) => Err(profile_error(error)),
    }
}

pub(crate) fn confirm<T>(ui: &mut Ui, offer: &mut Option<Alternative<T>>) -> Option<T> {
    let next = offer.as_ref()?;
    let (current, action, help) = if next.perceptual {
        ("Relative", "Use Perceptual", PERCEPTUAL_HELP)
    } else {
        ("Perceptual", "Use Relative", RELATIVE_HELP)
    };
    v2::setting_row(ui, "New profile", help, |ui| {
        ui.add(egui::Label::new(&next.label).truncate())
            .on_hover_text(&next.label);
    });
    ui.label(format!("This profile doesn’t support {current} intent."));
    let (accept, dismiss) = ui
        .horizontal_wrapped(|ui| {
            let accept = v2::help(ui.button(action), help).clicked();
            let dismiss = ui.button("Keep current profile").clicked();
            (accept, dismiss)
        })
        .inner;
    if accept || dismiss {
        ui.ctx().request_repaint();
        let next = offer.take()?;
        return accept.then_some(next.value);
    }
    None
}

const PERCEPTUAL_HELP: &str =
    "Fit colors into the output range while preserving differences between colors.";
const RELATIVE_HELP: &str =
    "Preserve colors the profile can reproduce and map other colors to the closest available match.";

pub(crate) fn intent_picker(ui: &mut Ui, title: &str, mut perceptual: bool) -> bool {
    ui.horizontal(|ui| {
        let help = "Choose how the profile maps colors into its available range.";
        let label = v2::help(ui.label(title), help);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let picker = v2::dropdown(title)
                .selected_text(if perceptual { "Perceptual" } else { "Relative" })
                .show_ui(ui, |ui| {
                    v2::help(
                        ui.selectable_value(&mut perceptual, false, "Relative"),
                        RELATIVE_HELP,
                    );
                    v2::help(
                        ui.selectable_value(&mut perceptual, true, "Perceptual"),
                        PERCEPTUAL_HELP,
                    );
                })
                .response
                .labelled_by(label.id);
            v2::help(picker, help);
        });
    });
    perceptual
}

impl Choice {
    pub(super) fn prepare(mut self, change: Change) -> Loaded {
        let display_request = match &change {
            Change::Display(_) => true,
            #[cfg(any(windows, target_os = "macos", test))]
            Change::Monitor(_) => true,
            _ => false,
        };
        match change {
            Change::Display(path) => self.display = Some(load(path)?),
            #[cfg(any(windows, target_os = "macos", test))]
            Change::Monitor(read) => {
                let (label, bytes) = read().ok_or(NO_DISPLAY_PROFILE)?;
                self.display = Some(named(label, bytes)?);
            }
            Change::Proof(path) => {
                let proof = load(path)?;
                return choose(&proof.label, self.perceptual, |perceptual| {
                    let mut choice = self.clone();
                    choice.proof = Some(proof.clone());
                    choice.proof_enabled = true;
                    choice.perceptual = perceptual;
                    choice.convert()
                });
            }
            Change::Srgb => self.display = None,
            Change::ProofEnabled(on) => self.proof_enabled = on,
            Change::Perceptual(on) => {
                self.perceptual = on;
                // An inactive proof can still be copied to Export. Validate the
                // intent now without replacing the live display transform.
                if !self.proof_enabled {
                    self.proof_enabled = true;
                    self.convert().map_err(profile_error)?;
                    return Ok(Prepared::Ready(Conversion::IdleIntent(on)));
                }
            }
            Change::ClearProof => {
                self.proof = None;
                self.proof_enabled = false;
            }
        }
        self.convert().map(Prepared::Ready).map_err(|error| {
            if display_request && matches!(error, Error::MissingTable("B2A1")) {
                "Choose a display profile that supports Relative intent.".into()
            } else {
                profile_error(error)
            }
        })
    }

    fn convert(self) -> Result<Conversion, rpe_icc::Error> {
        let display = self.display.as_ref().map(|p| &p.profile);
        // Proofing already includes its display leg. Never stack two transforms.
        let transform = if let Some(proof) = self.proof.as_ref().filter(|_| self.proof_enabled) {
            Some(Transform::proof(
                &proof.profile,
                display,
                intent(self.perceptual),
            )?)
        } else {
            display
                .map(|p| Transform::display(p, Intent::RelativeColorimetric))
                .transpose()?
        };
        Ok(Conversion::Replace(self, transform))
    }
}
