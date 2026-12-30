//! GUI orchestration for privacy-reviewed diagnostic bundles.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use rpe_diagnostics::{
    AppFacts, BundleBuilder, BundleInput, CatalogFacts, Fact, Preview, RedactionContext,
    RendererFacts, SanitizedSettings, SectionName, SystemFacts,
};

use crate::settings::Settings;

#[path = "feedback_flow.rs"]
pub(crate) mod feedback;

/// The filename offered in the save dialog. Must end with [`BUNDLE_SUFFIX`],
/// or [`bundle_path`] appends a second copy of it.
pub(crate) const DEFAULT_BUNDLE_NAME: &str = rpe_core::brand::DIAGNOSTICS_DEFAULT_NAME;
/// Matched when reopening a bundle, so it must stay stable.
const BUNDLE_SUFFIX: &str = rpe_core::brand::DIAGNOSTICS_SUFFIX;

#[derive(Clone, Debug)]
pub(crate) struct DiagnosticsDialog {
    pub(crate) input: BundleInput,
    pub(crate) preview: Preview,
    pub(crate) included: BTreeSet<SectionName>,
    pub(crate) error: Option<String>,
}

pub(crate) struct SupportFlow {
    pub(crate) diagnostics_dialog: Option<DiagnosticsDialog>,
    pub(crate) panic_recovery: crate::panic_recovery::PanicRecoveryFlow,
    pub(crate) feedback: feedback::FeedbackFlow,
    #[cfg(test)]
    pub(crate) diagnostics_save_path: Option<PathBuf>,
}

impl SupportFlow {
    pub(crate) fn disabled() -> Self {
        Self {
            diagnostics_dialog: None,
            panic_recovery: crate::panic_recovery::PanicRecoveryFlow::disabled(),
            feedback: Default::default(),
            #[cfg(test)]
            diagnostics_save_path: None,
        }
    }

    /// Feedback works everywhere. The crash report flow is Windows only.
    pub(crate) fn production() -> Self {
        let mut flow = Self::disabled();
        flow.feedback = feedback::FeedbackFlow::production();
        if cfg!(target_os = "windows") {
            flow.panic_recovery =
                crate::panic_recovery::PanicRecoveryFlow::new(crate::app_paths::data_dir(), None);
        }
        flow
    }

    /// The crash notice and the feedback window, with their background work.
    pub(crate) fn ui(&mut self, ctx: &egui::Context, status: &mut String, show_notice: bool) {
        self.panic_recovery.ui(ctx, status, show_notice);
        self.feedback.ui(ctx, status);
    }
}

impl DiagnosticsDialog {
    pub(crate) fn new(input: BundleInput) -> Result<Self, String> {
        let preview = BundleBuilder::default()
            .preview(&input)
            .map_err(|error| error.to_string())?;
        let included = preview.included_sections();
        Ok(Self {
            input,
            preview,
            included,
            error: None,
        })
    }

    pub(crate) fn build_selected(&self) -> Result<Vec<u8>, String> {
        BundleBuilder::default()
            .build_selected(&self.input, &self.included)
            .map_err(|error| error.to_string())
    }
}

pub(crate) fn collect(settings: &Settings) -> BundleInput {
    let logs_dir = crate::app_paths::logs_dir();
    collect_from(
        settings,
        &logs_dir,
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
        std::env::var_os("USER").or_else(|| std::env::var_os("USERNAME")),
    )
}

pub(crate) fn redaction_context() -> RedactionContext {
    redaction_context_from(
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
        std::env::var_os("USER").or_else(|| std::env::var_os("USERNAME")),
    )
}

fn redaction_context_from(
    home: Option<OsString>,
    user_profile: Option<OsString>,
    username: Option<OsString>,
) -> RedactionContext {
    RedactionContext {
        home_directories: [home, user_profile]
            .into_iter()
            .flatten()
            .map(|value| value.to_string_lossy().into_owned())
            .collect(),
        usernames: username
            .into_iter()
            .map(|value| value.to_string_lossy().into_owned())
            .collect(),
    }
}

fn collect_from(
    settings: &Settings,
    logs_dir: &Path,
    home: Option<OsString>,
    user_profile: Option<OsString>,
    username: Option<OsString>,
) -> BundleInput {
    let read_fact = |path: &Path, missing: &str| match std::fs::read(path) {
        Ok(bytes) => Fact::available(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Fact::omitted(missing),
        Err(_) => Fact::omitted("log could not be read"),
    };
    let panic_path = newest_panic_log(logs_dir);

    BundleInput {
        app: Fact::available(AppFacts {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            build_sha: env!("RPE_GIT_SHA").to_owned(),
        }),
        system: Fact::available(SystemFacts {
            platform: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
        }),
        renderer: Fact::available(RendererFacts {
            renderer: "OpenGL (glow)".to_owned(),
            gpu: "not exposed by the GUI renderer".to_owned(),
        }),
        catalog: Fact::available(CatalogFacts {
            schema_version: u32::try_from(rpe_catalog::SCHEMA_VERSION).unwrap_or_default(),
        }),
        settings: Fact::available(SanitizedSettings {
            auto_check_updates: settings.auto_check_updates,
            update_channel: settings.channel.label().to_owned(),
            clip_overlay_flash: settings.clip_overlay_flash,
        }),
        recent_app_log: read_fact(&logs_dir.join("app.log"), "no application log is available"),
        panic_backtrace: panic_path.as_deref().map_or_else(
            || Fact::omitted("no panic log is available"),
            |path| read_fact(path, "no panic log is available"),
        ),
        redaction: redaction_context_from(home, user_profile, username),
    }
}

fn newest_panic_log(logs_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(logs_dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.starts_with("panic-") && (name.ends_with(".log") || name.ends_with(".json"))
            })
        })
        .max_by_key(|entry| entry.file_name())
        .map(|entry| entry.path())
}

pub(crate) fn bundle_path(path: PathBuf) -> PathBuf {
    let already_has_suffix = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(BUNDLE_SUFFIX));
    if already_has_suffix {
        path
    } else {
        let mut name = path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_default();
        name.push(BUNDLE_SUFFIX);
        path.with_file_name(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The save dialog's default name must already carry the suffix, or
    /// `bundle_path` appends a second copy and the user is offered
    /// `...-diagnostics.zip.spiteroom-diagnostics.zip`. The Spiteroom rename
    /// broke exactly this by dropping the name's stem.
    #[test]
    fn default_bundle_name_is_not_double_suffixed() {
        assert!(
            DEFAULT_BUNDLE_NAME.ends_with(BUNDLE_SUFFIX),
            "{DEFAULT_BUNDLE_NAME} must end with {BUNDLE_SUFFIX}"
        );
        let path = bundle_path(PathBuf::from(DEFAULT_BUNDLE_NAME));
        assert_eq!(
            path,
            PathBuf::from(DEFAULT_BUNDLE_NAME),
            "an already-suffixed name must pass through unchanged"
        );
    }

    /// A name the user typed without the suffix still gets exactly one.
    #[test]
    fn bundle_path_appends_a_missing_suffix_once() {
        let path = bundle_path(PathBuf::from("my-report"));
        assert_eq!(path, PathBuf::from(format!("my-report{BUNDLE_SUFFIX}")));
        assert_eq!(bundle_path(path.clone()), path, "appending is idempotent");
    }

    #[test]
    fn collection_uses_only_allowlisted_settings_and_newest_panic() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.log"),
            b"hello C:\\Users\\alex\\photo.raw",
        )
        .unwrap();
        std::fs::write(dir.path().join("panic-10.log"), b"older").unwrap();
        std::fs::write(dir.path().join("panic-20.log"), b"newer alex@example.com").unwrap();
        let settings = Settings {
            auto_check_updates: false,
            clip_overlay_flash: true,
            ..Settings::default()
        };
        let input = collect_from(
            &settings,
            dir.path(),
            None,
            Some(OsString::from(r"C:\Users\alex")),
            Some(OsString::from("alex")),
        );
        let dialog = DiagnosticsDialog::new(input).unwrap();
        let log = dialog
            .preview
            .sections
            .iter()
            .find(|section| section.name == SectionName::RecentAppLog)
            .unwrap()
            .contents
            .as_deref()
            .unwrap();
        assert!(!log.contains("alex"));
        let panic = dialog
            .preview
            .sections
            .iter()
            .find(|section| section.name == SectionName::PanicBacktrace)
            .unwrap()
            .contents
            .as_deref()
            .unwrap();
        assert!(panic.contains("newer"));
        assert!(!panic.contains("example.com"));
    }

    #[test]
    fn bundle_path_enforces_the_diagnostics_suffix() {
        assert_eq!(
            bundle_path(PathBuf::from("support")),
            PathBuf::from("support.spiteroom-diagnostics.zip")
        );
        assert_eq!(
            bundle_path(PathBuf::from("support.SPITEROOM-DIAGNOSTICS.ZIP")),
            PathBuf::from("support.SPITEROOM-DIAGNOSTICS.ZIP")
        );
    }
}
