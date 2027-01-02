//! Session-only RGB output proofing. Profile preparation completes before
//! the current display conversion is replaced.
use std::{
    io::Read,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};

use eframe::egui;
use rpe_icc::{Error, Intent, Profile, Transform, MAX_PROFILE_BYTES};

#[derive(Clone)]
struct Selected {
    name: String,
    profile: Arc<Profile>,
    transform: Transform,
    intent: Intent,
}

#[derive(Default)]
pub(super) struct Choice {
    selected: Option<Selected>,
    enabled: bool,
    cleared_intent: Option<Intent>,
}

impl Choice {
    pub fn transform(&self) -> Option<Transform> {
        self.selected
            .as_ref()
            .filter(|_| self.enabled)
            .map(|profile| profile.transform.clone())
    }

    fn intent(&self) -> Intent {
        self.selected.as_ref().map_or(
            self.cleared_intent.unwrap_or(Intent::RelativeColorimetric),
            |selected| selected.intent,
        )
    }

    fn clear(&mut self) -> bool {
        self.cleared_intent = Some(self.intent());
        self.selected = None;
        std::mem::take(&mut self.enabled)
    }
}

enum Prepared {
    Replace(Selected),
    Offer(Selected),
    ChangeIntent(Selected),
}

type Preparation = Result<Prepared, String>;

#[derive(Default)]
pub(super) struct ControlResult {
    pub changed: bool,
    pub choose: bool,
}

#[derive(Default)]
pub(super) struct Proof {
    pub choice: Choice,
    // A display change supersedes any older interactive frame, even if a
    // subsequent slider gesture allows intermediate results again.
    pub min_id: u64,
    picking: bool,
    #[cfg(target_os = "ios")]
    grant: Option<crate::file_registry::Grant>,
    pending: Option<mpsc::Receiver<Preparation>>,
    cancel_flag: Arc<AtomicBool>,
    #[cfg(target_os = "ios")]
    pending_request: Option<spiteroom_ios_bridge::Request>,
    cancelled: bool,
    offer: Option<Selected>,
    error: Option<String>,
}

impl Proof {
    /// A chosen profile may still be arriving from Files or being prepared
    /// after leaving Develop. Keep catalog operations outside this work.
    pub(super) fn work_pending(&self) -> bool {
        if self.picking || self.pending.is_some() {
            return true;
        }
        #[cfg(target_os = "ios")]
        {
            self.grant.is_some()
        }
        #[cfg(not(target_os = "ios"))]
        {
            false
        }
    }

    /// Carry one preparation and the current choice across photo navigation.
    /// The render generation is local to the departing photo.
    pub fn take_session(&mut self) -> Self {
        let mut session = std::mem::take(self);
        session.min_id = 0;
        session
    }

    #[cfg(target_os = "ios")]
    pub(super) fn pick_profile(&mut self) {
        self.picking = crate::files::pick_profile();
        self.error = (!self.picking).then_some("Files is unavailable. Try again.".into());
    }

    fn prepare(
        &mut self,
        ctx: &egui::Context,
        build: impl FnOnce(Arc<AtomicBool>) -> Preparation + Send + 'static,
    ) {
        self.offer = None;
        self.error = None;
        self.cancelled = false;
        self.cancel_flag = Arc::default();
        let flag = self.cancel_flag.clone();
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = build(flag);
            if sender.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn cancel_preparation(&mut self) {
        self.cancelled = true;
        self.cancel_flag.store(true, Ordering::Relaxed);
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        #[cfg(target_os = "ios")]
        self.poll_picker(ctx);
        let result = match self.pending.as_ref().map(|r| r.try_recv()) {
            None => return false,
            Some(Err(mpsc::TryRecvError::Empty)) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return false;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Err("Couldn’t prepare this profile.".into())
            }
            Some(Ok(result)) => result,
        };
        self.pending = None;
        #[cfg(target_os = "ios")]
        let interrupted = self
            .pending_request
            .take()
            .is_some_and(|request| request.cancelled());
        if std::mem::take(&mut self.cancelled) {
            return false;
        }
        #[cfg(target_os = "ios")]
        if interrupted {
            self.error = Some("Profile preparation interrupted. Try again.".into());
            return false;
        }
        match result {
            Ok(Prepared::Replace(selected)) => self.activate(selected),
            Ok(Prepared::ChangeIntent(selected)) => {
                self.choice.selected = Some(selected);
                self.choice.enabled
            }
            Ok(Prepared::Offer(selected)) => {
                self.offer = Some(selected);
                false
            }
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }

    fn activate(&mut self, selected: Selected) -> bool {
        self.choice.selected = Some(selected);
        self.choice.enabled = true;
        true
    }

    fn choose_intent(&mut self, ctx: &egui::Context, intent: Intent) {
        if let Some(selected) = self.choice.selected.clone() {
            self.prepare(ctx, move |_| {
                convert(selected.name, selected.profile, intent)
                    .map(Prepared::ChangeIntent)
                    .map_err(profile_error)
            });
        }
    }

    #[cfg(target_os = "ios")]
    fn poll_picker(&mut self, ctx: &egui::Context) {
        use spiteroom_ios_bridge::native::NativeProvider;
        if self.picking {
            if let Some(selection) = crate::files::take_profile_selection() {
                self.picking = false;
                self.error = selection.error;
                self.grant = selection.grants.into_iter().next();
            }
        }
        if let (Some(grant), Some(request)) = (self.grant.as_ref(), crate::lifecycle::request()) {
            let grant = grant.clone();
            self.grant = None;
            let intent = self.choice.intent();
            self.pending_request = Some(request.clone());
            self.prepare(ctx, move |flag| {
                prepare_granted_profile(
                    &NativeProvider,
                    &grant.bookmark,
                    grant.name,
                    intent,
                    request,
                    flag,
                )
            });
        }
        if self.picking || self.grant.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

fn read_profile_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|_| "Couldn’t open this profile.")?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err("Choose an ICC or ICM file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Couldn’t read this profile.")?;
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(profile_error(Error::TooLarge));
    }
    Ok(bytes)
}

#[cfg(any(target_os = "ios", test))]
fn prepare_granted_profile<P>(
    provider: &P,
    bookmark: &[u8],
    name: String,
    intent: Intent,
    request: spiteroom_ios_bridge::Request,
    flag: Arc<AtomicBool>,
) -> Preparation
where
    P: spiteroom_ios_bridge::Provider,
    P::Lease: spiteroom_ios_bridge::resolver::ReadableLease,
{
    use spiteroom_ios_bridge::resolver::ReadableLease;
    let request = request.with_cancellation_flag(flag);
    let interrupted = || "Profile preparation interrupted. Try again.".to_owned();
    if request.cancelled() {
        return Err(interrupted());
    }
    let lease = provider
        .acquire(bookmark, Path::new(""), &request)
        .map_err(|error| {
            if request.cancelled() || error == spiteroom_ios_bridge::AccessError::Cancelled {
                interrupted()
            } else {
                "Couldn’t open this profile in Files.".to_owned()
            }
        })?;
    if request.cancelled() {
        return Err(interrupted());
    }
    let bytes = read_profile_bytes(lease.path());
    // File coordination is needed only while collecting the bounded bytes.
    drop(lease);
    if request.cancelled() {
        return Err(interrupted());
    }
    let result = prepare_profile(name, &bytes?, intent);
    if request.cancelled() {
        return Err(interrupted());
    }
    result
}

fn prepare_profile(name: String, bytes: &[u8], intent: Intent) -> Preparation {
    let profile = Arc::new(Profile::from_bytes(bytes).map_err(profile_error)?);
    match convert(name.clone(), profile.clone(), intent) {
        Ok(selected) => Ok(Prepared::Replace(selected)),
        Err(Error::MissingTable("B2A0" | "B2A1")) => {
            let alternative = if intent == Intent::Perceptual {
                Intent::RelativeColorimetric
            } else {
                Intent::Perceptual
            };
            convert(name, profile, alternative)
                .map(Prepared::Offer)
                .map_err(|_| {
                    "Choose an RGB profile that supports Relative or Perceptual intent.".into()
                })
        }
        Err(error) => Err(profile_error(error)),
    }
}

fn convert(
    name: String,
    profile: Arc<Profile>,
    intent: Intent,
) -> std::result::Result<Selected, Error> {
    let transform = Transform::proof(&profile, None, intent)?;
    Ok(Selected {
        name,
        profile,
        transform,
        intent,
    })
}

fn profile_error(error: Error) -> String {
    match error {
        Error::TooLarge => "Choose an RGB profile of 8 MiB or less.",
        Error::MissingTable("A2B1") => "Choose an RGB profile that supports soft proofing.",
        Error::MissingTable(_) => {
            "This profile can’t use that color mapping. Try another intent or profile."
        }
        _ => "Couldn’t use this file. Choose a valid RGB ICC or ICM profile.",
    }
    .into()
}

#[cfg(test)]
#[path = "proof_tests.rs"]
mod tests;
#[path = "proof_ui.rs"]
mod ui;
