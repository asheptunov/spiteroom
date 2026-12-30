//! What a person typed, and the request it becomes.

use chrono::Utc;
use rpe_intake::{
    current_architecture, current_platform, AppInfo, Architecture, Attachment, BugReport, Consent,
    FeatureRequest, Payload, Platform, Submission, SubmissionId, UtcTimestamp, MAX_LONG_TEXT_BYTES,
};

/// The contract's limit for short text, in bytes.
pub(crate) const TITLE_BYTES: usize = 256;
/// Leaves room for an email address, which travels under the description.
pub(crate) const DESCRIPTION_BYTES: usize = MAX_LONG_TEXT_BYTES - EMAIL_BYTES - CONTACT.len();
/// The longest address mail systems accept.
pub(crate) const EMAIL_BYTES: usize = 254;
pub(crate) const LOG_BYTES: usize = MAX_LONG_TEXT_BYTES;
/// The contract has no contact field, so the address ends the description.
const CONTACT: &str = "\n\nContact allowed: ";
/// Which wording of "what is sent" the person agreed to by choosing Send.
const DISCLOSURE: &str = "feedback-2";
/// The wording shown when images go with the report.
pub(crate) const IMAGE_DISCLOSURE: &str = "feedback-3";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Problem,
    Suggestion,
}

impl Kind {
    pub(crate) const ALL: [Kind; 2] = [Kind::Problem, Kind::Suggestion];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Problem => "Problem",
            Kind::Suggestion => "Suggestion",
        }
    }

    pub(crate) fn title_hint(self) -> &'static str {
        match self {
            Kind::Problem => "Short summary of the problem",
            Kind::Suggestion => "Short summary of the suggestion",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Kind::Problem => "What did you do, and what happened?",
            Kind::Suggestion => "What would you like to do?",
        }
    }

    pub(crate) fn received(self) -> &'static str {
        match self {
            Kind::Problem => "We received your report. Thank you.",
            Kind::Suggestion => "We received your feedback. Thank you.",
        }
    }
}

/// The words of a report. Its images are kept beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Draft {
    pub kind: Kind,
    pub title: String,
    pub description: String,
    /// Whether `email` may be used to reply.
    pub contact: bool,
    pub email: String,
    /// Send the recent app log with a problem.
    pub with_log: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            kind: Kind::Problem,
            title: String::new(),
            description: String::new(),
            contact: false,
            email: String::new(),
            with_log: true,
        }
    }
}

impl Draft {
    pub(crate) fn is_empty(&self) -> bool {
        self.title.is_empty() && self.description.is_empty() && self.email.is_empty()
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
            (false, false) if !self.contact => None,
            (false, false) if self.email.trim().is_empty() => Some("Add your email address."),
            (false, false) if !looks_like_email(self.email.trim()) => {
                Some("Check your email address.")
            }
            (false, false) => None,
        }
    }

    /// Whether the app log goes with this kind of report.
    pub(crate) fn sends_log(&self) -> bool {
        self.kind == Kind::Problem && self.with_log
    }

    fn payload(&self, log: Option<&str>) -> Payload {
        let title = self.title.trim().to_owned();
        let mut description = self.description.trim().to_owned();
        if self.contact {
            description.push_str(CONTACT);
            description.push_str(self.email.trim());
        }
        match self.kind {
            Kind::Problem => Payload::BugReport(BugReport {
                title,
                description,
                steps: None,
                expected: None,
                // The contract's place for what the app did.
                actual: log.filter(|_| self.with_log).map(str::to_owned),
            }),
            Kind::Suggestion => Payload::FeatureRequest(FeatureRequest {
                title,
                description,
                use_case: None,
            }),
        }
    }

    /// The text of a queued report, to edit again after a refusal.
    pub(crate) fn from_payload(payload: &Payload) -> Option<Self> {
        let (kind, title, description, with_log) = match payload {
            Payload::BugReport(p) => (Kind::Problem, &p.title, &p.description, p.actual.is_some()),
            Payload::FeatureRequest(p) => (Kind::Suggestion, &p.title, &p.description, true),
            _ => return None,
        };
        let (description, email) = description
            .rsplit_once(CONTACT)
            .filter(|(_, email)| looks_like_email(email))
            .map_or((description.as_str(), None), |(text, email)| {
                (text, Some(email))
            });
        Some(Self {
            kind,
            title: title.clone(),
            description: description.to_owned(),
            contact: email.is_some(),
            email: email.unwrap_or_default().to_owned(),
            with_log,
        })
    }

    /// Whether `other` would send the same words.
    pub(crate) fn same_report(&self, other: &Self) -> bool {
        self.payload(None) == other.payload(None)
    }

    /// `log` is the excerpt the window showed.
    pub(crate) fn submission(&self, build_sha: &str, log: Option<&str>) -> Submission {
        let now = UtcTimestamp::from_datetime(Utc::now());
        // A report with images declares them in its own request (`rpe_intake`).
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
                diagnostic_attachment: self.sends_log() && log.is_some(),
            },
            self.payload(log),
            attachments,
        )
    }
}

/// Enough to catch a slip. Only sending mail can prove an address.
fn looks_like_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !text.contains(|c: char| c.is_whitespace() || c.is_control())
        && !domain.contains('@')
        && domain.contains('.')
        && domain.split('.').all(|part| !part.is_empty())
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
