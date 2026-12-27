//! What a person typed, and the request it becomes.

use chrono::Utc;
use rpe_intake::{
    current_architecture, current_platform, AppInfo, Architecture, Attachment, BugReport, Consent,
    FeatureRequest, Payload, Platform, Submission, SubmissionId, UtcTimestamp, MAX_LONG_TEXT_BYTES,
};

/// The contract's limit for short text, in bytes.
pub(crate) const TITLE_BYTES: usize = 256;
pub(crate) const DESCRIPTION_BYTES: usize = MAX_LONG_TEXT_BYTES;
/// Which wording of "what is sent" the person agreed to by choosing Send.
const DISCLOSURE: &str = "feedback-1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Problem,
    Idea,
}

impl Kind {
    pub(crate) const ALL: [Kind; 2] = [Kind::Problem, Kind::Idea];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Problem => "Problem",
            Kind::Idea => "Idea",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Kind::Problem => "What did you do, and what happened?",
            Kind::Idea => "What would you like to do?",
        }
    }
}

/// Images will join this once the server accepts them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub kind: Kind,
    pub title: String,
    pub description: String,
}

impl Draft {
    pub(crate) fn is_empty(&self) -> bool {
        self.title.is_empty() && self.description.is_empty()
    }

    /// Why this can't be sent yet.
    pub(crate) fn missing(&self) -> Option<&'static str> {
        match (
            self.title.trim().is_empty(),
            self.description.trim().is_empty(),
        ) {
            (true, true) => Some("Add a title and a description."),
            (true, false) => Some("Add a title."),
            (false, true) => Some("Add a description."),
            (false, false) => None,
        }
    }

    fn payload(&self) -> Payload {
        let title = self.title.trim().to_owned();
        let description = self.description.trim().to_owned();
        match self.kind {
            Kind::Problem => Payload::BugReport(BugReport {
                title,
                description,
                steps: None,
                expected: None,
                actual: None,
            }),
            Kind::Idea => Payload::FeatureRequest(FeatureRequest {
                title,
                description,
                use_case: None,
            }),
        }
    }

    /// The text of a queued report, to edit again after a refusal.
    pub(crate) fn from_payload(payload: &Payload) -> Option<Self> {
        let (kind, title, description) = match payload {
            Payload::BugReport(p) => (Kind::Problem, &p.title, &p.description),
            Payload::FeatureRequest(p) => (Kind::Idea, &p.title, &p.description),
            _ => return None,
        };
        Some(Self {
            kind,
            title: title.clone(),
            description: description.clone(),
        })
    }

    /// Whether `other` would send the same report.
    pub(crate) fn same_report(&self, other: &Self) -> bool {
        self.payload() == other.payload()
    }

    pub(crate) fn submission(&self, build_sha: &str) -> Submission {
        let now = UtcTimestamp::from_datetime(Utc::now());
        // Images and their attachment descriptors go here.
        let attachments: Vec<Attachment> = Vec::new();
        Submission::new(
            SubmissionId::new(),
            now.clone(),
            AppInfo {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                build_sha: build_sha.to_owned(),
            },
            current_platform(),
            current_architecture(),
            Consent {
                disclosure_version: DISCLOSURE.into(),
                actioned_at: now,
                report_content: true,
                diagnostic_attachment: false,
            },
            self.payload(),
            attachments,
        )
    }
}

/// The server refuses anything but a full commit hash.
pub(crate) fn usable_build(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn system() -> &'static str {
    match current_platform() {
        Platform::Windows => "Windows",
        Platform::Macos => "macOS",
        Platform::Linux => "Linux",
    }
}

pub(crate) fn processor() -> &'static str {
    match current_architecture() {
        Architecture::X86_64 => "Intel or AMD (x86_64)",
        Architecture::Aarch64 => "ARM (aarch64)",
    }
}

/// A text field's contents, held to a size in bytes. Typing and pasting stop at
/// the last whole character that fits.
pub(crate) struct Limited<'a> {
    pub text: &'a mut String,
    pub max: usize,
    /// Set when text was left out.
    pub full: &'a mut bool,
}

impl egui::TextBuffer for Limited<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, insert: &str, char_index: usize) -> usize {
        let mut end = insert.len().min(self.max.saturating_sub(self.text.len()));
        while !insert.is_char_boundary(end) {
            end -= 1;
        }
        *self.full |= end < insert.len();
        self.text.insert_text(&insert[..end], char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        if !range.is_empty() {
            *self.full = false;
        }
        self.text.delete_char_range(range);
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Limited<'static>>()
    }
}
