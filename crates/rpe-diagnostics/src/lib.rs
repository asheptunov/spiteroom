//! Deterministic, privacy-allowlisted diagnostic bundles.
//!
//! Every fact is injected by the caller. This crate never reads the process
//! environment, application logs, catalog, image data, or network on its own.
//! The fixed section model deliberately has no arbitrary metadata map.
//!
//! Text redaction is deliberately safety-first and ordered: malformed UTF-8
//! becomes the replacement character; injected home prefixes, email-like
//! strings, home-relative and absolute paths, image filenames, and injected
//! usernames are replaced in that order. Only after redaction is the newest
//! portion of the application log retained. Overlapping injected values use
//! longest-first replacement with lexical tie-breaking, so the same logical
//! input always produces the same bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::Builder as TempFileBuilder;
use thiserror::Error;

pub const BUNDLE_SCHEMA_VERSION: u32 = 1;

/// Explicit live measurement for the developer overlay only. Bundle
/// construction never samples the process or includes this measurement.
pub fn process_rss_bytes() -> Option<usize> {
    memory_stats::memory_stats().map(|stats| stats.physical_mem)
}

#[test]
fn process_memory_when_supported_has_a_positive_size() {
    assert!(process_rss_bytes().is_none_or(|bytes| bytes > 0));
}
pub const DEFAULT_MAX_LOG_BYTES: usize = 256 * 1024;
pub const DEFAULT_MAX_SECTION_BYTES: usize = 512 * 1024;
pub const DEFAULT_MAX_TOTAL_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRY_COUNT: usize = 16;

const MANIFEST_NAME: &str = "manifest.json";
const ZIP_UTF8_FLAG: u16 = 0x0800;
const ZIP_FIXED_DATE: u16 = 33; // 1980-01-01, the earliest DOS date.

/// An injected fact or a safe explanation for its absence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact<T> {
    Available(T),
    Omitted { reason: String },
}

impl<T> Fact<T> {
    pub fn available(value: T) -> Self {
        Self::Available(value)
    }

    pub fn omitted(reason: impl Into<String>) -> Self {
        Self::Omitted {
            reason: reason.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFacts {
    pub version: String,
    pub build_sha: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemFacts {
    pub platform: String,
    pub architecture: String,
}

/// Renderer and GPU names only; no driver paths or arbitrary fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RendererFacts {
    pub renderer: String,
    pub gpu: String,
}

/// Catalog format only; catalog rows and paths cannot be represented here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogFacts {
    pub schema_version: u32,
}

/// Explicit settings allowlist. Path-bearing folder state is absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizedSettings {
    pub auto_check_updates: bool,
    pub update_channel: String,
    pub clip_overlay_flash: bool,
}

/// Sensitive values known to the caller and removed from diagnostic text.
/// Longer overlapping values win; equal-length values sort lexically.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactionContext {
    pub home_directories: Vec<String>,
    pub usernames: Vec<String>,
}

/// Complete allowlisted input. Raw paths appear only as redaction targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleInput {
    pub app: Fact<AppFacts>,
    pub system: Fact<SystemFacts>,
    pub renderer: Fact<RendererFacts>,
    pub catalog: Fact<CatalogFacts>,
    pub settings: Fact<SanitizedSettings>,
    pub recent_app_log: Fact<Vec<u8>>,
    pub panic_backtrace: Fact<Vec<u8>>,
    pub redaction: RedactionContext,
}

/// Fixed bundle sections, ordered by lexical archive name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SectionName {
    App,
    Catalog,
    PanicBacktrace,
    RecentAppLog,
    Renderer,
    Settings,
    System,
}

impl SectionName {
    pub const ALL: [Self; 7] = [
        Self::App,
        Self::Catalog,
        Self::PanicBacktrace,
        Self::RecentAppLog,
        Self::Renderer,
        Self::Settings,
        Self::System,
    ];

    pub const fn archive_name(self) -> &'static str {
        match self {
            Self::App => "app.json",
            Self::Catalog => "catalog.json",
            Self::PanicBacktrace => "panic.txt",
            Self::RecentAppLog => "recent-app-log.txt",
            Self::Renderer => "renderer.json",
            Self::Settings => "settings.json",
            Self::System => "system.json",
        }
    }
}

impl fmt::Display for SectionName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.archive_name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundlePolicy {
    pub max_log_bytes: usize,
    pub max_section_bytes: usize,
    pub max_total_uncompressed_bytes: usize,
    /// Includes `manifest.json`.
    pub max_entry_count: usize,
}

impl Default for BundlePolicy {
    fn default() -> Self {
        Self {
            max_log_bytes: DEFAULT_MAX_LOG_BYTES,
            max_section_bytes: DEFAULT_MAX_SECTION_BYTES,
            max_total_uncompressed_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_entry_count: DEFAULT_MAX_ENTRY_COUNT,
        }
    }
}

/// Redacted UTF-8 suitable for an exact pre-export preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewSection {
    pub name: SectionName,
    pub archive_name: &'static str,
    pub included_by_default: bool,
    pub uncompressed_bytes: Option<usize>,
    pub contents: Option<String>,
    pub omitted_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub schema_version: u32,
    pub sections: Vec<PreviewSection>,
    /// Excludes the manifest, whose hashes intentionally are not recursive.
    pub total_uncompressed_bytes: usize,
}

impl Preview {
    pub fn included_sections(&self) -> BTreeSet<SectionName> {
        self.sections
            .iter()
            .filter(|section| section.included_by_default)
            .map(|section| section.name)
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    pub bundle_schema_version: u32,
    pub app_version: Option<String>,
    pub build_sha: Option<String>,
    pub platform: Option<String>,
    pub architecture: Option<String>,
    pub included_sections: Vec<String>,
    pub omitted_sections: Vec<ManifestOmission>,
    pub entries: Vec<ManifestEntry>,
    /// Excludes `manifest.json` to avoid self-referential length accounting.
    pub total_uncompressed_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestOmission {
    pub name: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub name: String,
    pub uncompressed_bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Error)]
pub enum BundleError {
    #[error("section {section} is {actual} bytes; limit is {limit}")]
    SectionTooLarge {
        section: SectionName,
        actual: usize,
        limit: usize,
    },
    #[error("bundle content is {actual} bytes; limit is {limit}")]
    BundleTooLarge { actual: usize, limit: usize },
    #[error("archive has {actual} entries; limit is {limit}")]
    TooManyEntries { actual: usize, limit: usize },
    #[error("failed to serialize {section}: {source}")]
    Serialize {
        section: SectionName,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to serialize manifest: {0}")]
    ManifestSerialize(#[source] serde_json::Error),
    #[error("archive metadata exceeds ZIP32 limits")]
    ArchiveTooLarge,
    #[error("archive write failed: {0}")]
    ArchiveIo(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum WriteBundleError {
    #[error("destination {0} has no parent directory")]
    MissingParent(PathBuf),
    #[error("could not create destination directory {path}: {source}")]
    CreateParent {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not create temporary bundle next to {path}: {source}")]
    CreateTemporary {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not write temporary bundle for {path}: {source}")]
    WriteTemporary {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not replace {path}: {source}")]
    Replace {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Clone, Debug)]
pub struct BundleBuilder {
    policy: BundlePolicy,
}

impl Default for BundleBuilder {
    fn default() -> Self {
        Self::new(BundlePolicy::default())
    }
}

impl BundleBuilder {
    pub fn new(policy: BundlePolicy) -> Self {
        Self { policy }
    }

    pub fn policy(&self) -> &BundlePolicy {
        &self.policy
    }

    /// Oversize sections remain visible so a caller can deselect them. Hard
    /// limits are enforced when the selected archive is built.
    pub fn preview(&self, input: &BundleInput) -> Result<Preview, BundleError> {
        let prepared = self.prepare(input)?;
        let mut total = 0usize;
        let sections = SectionName::ALL
            .into_iter()
            .map(|name| match prepared.sections.get(&name) {
                Some(PreparedSection::Available(bytes)) => {
                    total = total.saturating_add(bytes.len());
                    PreviewSection {
                        name,
                        archive_name: name.archive_name(),
                        included_by_default: true,
                        uncompressed_bytes: Some(bytes.len()),
                        contents: Some(String::from_utf8_lossy(bytes).into_owned()),
                        omitted_reason: None,
                    }
                }
                Some(PreparedSection::Omitted(reason)) => PreviewSection {
                    name,
                    archive_name: name.archive_name(),
                    included_by_default: false,
                    uncompressed_bytes: None,
                    contents: None,
                    omitted_reason: Some(reason.clone()),
                },
                None => unreachable!("all fixed sections are prepared"),
            })
            .collect();
        Ok(Preview {
            schema_version: BUNDLE_SCHEMA_VERSION,
            sections,
            total_uncompressed_bytes: total,
        })
    }

    pub fn build(&self, input: &BundleInput) -> Result<Vec<u8>, BundleError> {
        let selection = SectionName::ALL.into_iter().collect();
        self.build_selected(input, &selection)
    }

    pub fn build_selected(
        &self,
        input: &BundleInput,
        included: &BTreeSet<SectionName>,
    ) -> Result<Vec<u8>, BundleError> {
        let prepared = self.prepare(input)?;
        let mut entries = BTreeMap::<String, Vec<u8>>::new();
        let mut omissions = Vec::new();
        for name in SectionName::ALL {
            match prepared.sections.get(&name) {
                Some(PreparedSection::Available(bytes)) if included.contains(&name) => {
                    if bytes.len() > self.policy.max_section_bytes {
                        return Err(BundleError::SectionTooLarge {
                            section: name,
                            actual: bytes.len(),
                            limit: self.policy.max_section_bytes,
                        });
                    }
                    entries.insert(name.archive_name().to_owned(), bytes.clone());
                }
                Some(PreparedSection::Available(_)) => omissions.push(ManifestOmission {
                    name: name.archive_name().to_owned(),
                    reason: "excluded by user".to_owned(),
                }),
                Some(PreparedSection::Omitted(reason)) => omissions.push(ManifestOmission {
                    name: name.archive_name().to_owned(),
                    reason: reason.clone(),
                }),
                None => unreachable!("all fixed sections are prepared"),
            }
        }

        let total = entries.values().try_fold(0usize, |sum, bytes| {
            sum.checked_add(bytes.len())
                .ok_or(BundleError::ArchiveTooLarge)
        })?;
        if total > self.policy.max_total_uncompressed_bytes {
            return Err(BundleError::BundleTooLarge {
                actual: total,
                limit: self.policy.max_total_uncompressed_bytes,
            });
        }
        let entry_count = entries
            .len()
            .checked_add(1)
            .ok_or(BundleError::ArchiveTooLarge)?;
        if entry_count > self.policy.max_entry_count {
            return Err(BundleError::TooManyEntries {
                actual: entry_count,
                limit: self.policy.max_entry_count,
            });
        }

        let manifest = prepared.manifest(entries.iter(), omissions, total);
        let mut manifest_bytes =
            serde_json::to_vec_pretty(&manifest).map_err(BundleError::ManifestSerialize)?;
        manifest_bytes.push(b'\n');
        entries.insert(MANIFEST_NAME.to_owned(), manifest_bytes);
        write_zip(entries)
    }

    fn prepare(&self, input: &BundleInput) -> Result<PreparedBundle, BundleError> {
        let redactor = Redactor::new(&input.redaction);
        let mut sections = BTreeMap::new();
        sections.insert(
            SectionName::App,
            prepare_json(SectionName::App, &input.app, &redactor)?,
        );
        sections.insert(
            SectionName::Catalog,
            prepare_json(SectionName::Catalog, &input.catalog, &redactor)?,
        );
        sections.insert(
            SectionName::PanicBacktrace,
            prepare_text(&input.panic_backtrace, &redactor, None),
        );
        sections.insert(
            SectionName::RecentAppLog,
            prepare_text(
                &input.recent_app_log,
                &redactor,
                Some(self.policy.max_log_bytes),
            ),
        );
        sections.insert(
            SectionName::Renderer,
            prepare_json(SectionName::Renderer, &input.renderer, &redactor)?,
        );
        sections.insert(
            SectionName::Settings,
            prepare_json(SectionName::Settings, &input.settings, &redactor)?,
        );
        sections.insert(
            SectionName::System,
            prepare_json(SectionName::System, &input.system, &redactor)?,
        );

        let (app_version, build_sha) = match &input.app {
            Fact::Available(app) => (Some(app.version.clone()), Some(app.build_sha.clone())),
            Fact::Omitted { .. } => (None, None),
        };
        let (platform, architecture) = match &input.system {
            Fact::Available(system) => (
                Some(system.platform.clone()),
                Some(system.architecture.clone()),
            ),
            Fact::Omitted { .. } => (None, None),
        };
        Ok(PreparedBundle {
            sections,
            app_version,
            build_sha,
            platform,
            architecture,
        })
    }
}

/// Creates parents, writes and syncs a unique sibling temporary, then replaces
/// the destination. A failed operation never exposes a partial destination.
pub fn write_bundle(path: &Path, bytes: &[u8]) -> Result<(), WriteBundleError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| WriteBundleError::MissingParent(path.to_path_buf()))?;
    std::fs::create_dir_all(parent).map_err(|source| WriteBundleError::CreateParent {
        path: parent.to_path_buf(),
        source,
    })?;
    let mut temporary = TempFileBuilder::new()
        .prefix(".spiteroom-diagnostics-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|source| WriteBundleError::CreateTemporary {
            path: path.to_path_buf(),
            source,
        })?;
    temporary
        .write_all(bytes)
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|source| WriteBundleError::WriteTemporary {
            path: path.to_path_buf(),
            source,
        })?;
    temporary
        .persist(path)
        .map_err(|error| WriteBundleError::Replace {
            path: path.to_path_buf(),
            source: error.error,
        })?;
    Ok(())
}

#[derive(Clone, Debug)]
enum PreparedSection {
    Available(Vec<u8>),
    Omitted(String),
}

struct PreparedBundle {
    sections: BTreeMap<SectionName, PreparedSection>,
    app_version: Option<String>,
    build_sha: Option<String>,
    platform: Option<String>,
    architecture: Option<String>,
}

impl PreparedBundle {
    fn manifest<'a>(
        &self,
        entries: impl Iterator<Item = (&'a String, &'a Vec<u8>)>,
        omitted_sections: Vec<ManifestOmission>,
        total_uncompressed_bytes: usize,
    ) -> BundleManifest {
        let entries: Vec<_> = entries
            .map(|(name, bytes)| ManifestEntry {
                name: name.clone(),
                uncompressed_bytes: bytes.len(),
                sha256: sha256_hex(bytes),
            })
            .collect();
        BundleManifest {
            bundle_schema_version: BUNDLE_SCHEMA_VERSION,
            app_version: self.app_version.clone(),
            build_sha: self.build_sha.clone(),
            platform: self.platform.clone(),
            architecture: self.architecture.clone(),
            included_sections: entries.iter().map(|entry| entry.name.clone()).collect(),
            omitted_sections,
            entries,
            total_uncompressed_bytes,
        }
    }
}

fn prepare_json<T: Serialize>(
    section: SectionName,
    fact: &Fact<T>,
    redactor: &Redactor,
) -> Result<PreparedSection, BundleError> {
    match fact {
        Fact::Available(value) => {
            let mut bytes = serde_json::to_vec_pretty(value)
                .map_err(|source| BundleError::Serialize { section, source })?;
            bytes.push(b'\n');
            Ok(PreparedSection::Available(bytes))
        }
        Fact::Omitted { reason } => Ok(PreparedSection::Omitted(redactor.redact(reason))),
    }
}

fn prepare_text(
    fact: &Fact<Vec<u8>>,
    redactor: &Redactor,
    newest_tail: Option<usize>,
) -> PreparedSection {
    match fact {
        Fact::Available(bytes) => {
            let redacted = redactor.redact(&String::from_utf8_lossy(bytes));
            let redacted = match newest_tail {
                Some(limit) => newest_utf8_tail(&redacted, limit),
                None => redacted,
            };
            PreparedSection::Available(redacted.into_bytes())
        }
        Fact::Omitted { reason } => PreparedSection::Omitted(redactor.redact(reason)),
    }
}

fn newest_utf8_tail(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut start = value.len() - max_bytes;
    while !value.is_char_boundary(start) {
        start += 1;
    }
    value[start..].to_owned()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct Redactor {
    homes: Vec<Regex>,
    usernames: Vec<Regex>,
    email: Regex,
    quoted_home_path: Regex,
    home_path: Regex,
    quoted_absolute_path: Regex,
    windows_path: Regex,
    unix_path: Regex,
    image_filename: Regex,
}

/// Apply the same privacy filtering used by diagnostic bundle previews to a
/// bounded piece of text that will be shown before submission.
pub fn redact_text(input: &str, context: &RedactionContext) -> String {
    Redactor::new(context).redact(input)
}

impl Redactor {
    fn new(context: &RedactionContext) -> Self {
        Self {
            homes: replacement_patterns(&context.home_directories),
            usernames: replacement_patterns(&context.usernames),
            email: Regex::new(r"(?i)\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b")
                .expect("static email regex"),
            quoted_home_path: Regex::new(r#"<HOME>[\\/][^"\r\n]+"#)
                .expect("static quoted home regex"),
            home_path: Regex::new(r#"<HOME>[\\/][^\s<>"']+"#)
                .expect("static home regex"),
            quoted_absolute_path: Regex::new(
                r#"(?i)"(?:[a-z]:[\\/]|\\\\|/(?:users|home|private|var|tmp|volumes|mnt|opt|etc)/)[^"\r\n]+""#,
            )
            .expect("static quoted path regex"),
            windows_path: Regex::new(r#"(?i)(?:[a-z]:[\\/]|\\\\)[^\s<>"']+"#)
                .expect("static Windows path regex"),
            unix_path: Regex::new(
                r#"(^|[\s(='"])(/(?:users|home|private|var|tmp|volumes|mnt|opt|etc)/[^\s<>"']+)"#,
            )
            .expect("static Unix path regex"),
            image_filename: Regex::new(
                r#"(?i)\b[^\s/\\<>"']+\.(?:arw|cr2|cr3|dng|nef|nrw|orf|raf|rw2|pef|srw|jpg|jpeg|png|tif|tiff|heic)\b"#,
            )
            .expect("static image filename regex"),
        }
    }

    fn redact(&self, input: &str) -> String {
        let mut output = input.to_owned();
        for pattern in &self.homes {
            output = pattern.replace_all(&output, "<HOME>").into_owned();
        }
        output = self.email.replace_all(&output, "<EMAIL>").into_owned();
        output = self
            .quoted_home_path
            .replace_all(&output, "<HOME>/<PATH>")
            .into_owned();
        output = self
            .home_path
            .replace_all(&output, "<HOME>/<PATH>")
            .into_owned();
        output = self
            .quoted_absolute_path
            .replace_all(&output, "\"<PATH>\"")
            .into_owned();
        output = self
            .windows_path
            .replace_all(&output, "<PATH>")
            .into_owned();
        output = self.unix_path.replace_all(&output, "$1<PATH>").into_owned();
        output = self
            .image_filename
            .replace_all(&output, "<FILENAME>")
            .into_owned();
        for pattern in &self.usernames {
            output = pattern.replace_all(&output, "<USER>").into_owned();
        }
        output
    }
}

fn replacement_patterns(values: &[String]) -> Vec<Regex> {
    let mut values: Vec<_> = values.iter().filter(|value| !value.is_empty()).collect();
    values.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    values.dedup();
    values
        .into_iter()
        .map(|value| {
            RegexBuilder::new(&regex::escape(value))
                .case_insensitive(true)
                .build()
                .expect("escaped literal is valid regex")
        })
        .collect()
}

struct ZipEntry {
    name: String,
    crc32: u32,
    size: u32,
    local_offset: u32,
}

/// Writes a ZIP32 archive with stored entries, lexical ordering, UTF-8 names,
/// and a fixed 1980 timestamp. Compression is intentionally omitted because it
/// can vary by library/version while these bundles are already tightly bounded.
fn write_zip(entries: BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, BundleError> {
    let mut output = Vec::new();
    let mut central = Vec::with_capacity(entries.len());
    for (name, contents) in entries {
        let name_len = u16::try_from(name.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
        let size = u32::try_from(contents.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
        let local_offset = u32::try_from(output.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
        let crc32 = crc32fast::hash(&contents);
        u32le(&mut output, 0x0403_4b50)?;
        u16le(&mut output, 20)?;
        u16le(&mut output, ZIP_UTF8_FLAG)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, ZIP_FIXED_DATE)?;
        u32le(&mut output, crc32)?;
        u32le(&mut output, size)?;
        u32le(&mut output, size)?;
        u16le(&mut output, name_len)?;
        u16le(&mut output, 0)?;
        output.extend_from_slice(name.as_bytes());
        output.extend_from_slice(&contents);
        central.push(ZipEntry {
            name,
            crc32,
            size,
            local_offset,
        });
    }

    let central_offset = u32::try_from(output.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
    for entry in &central {
        let name_len = u16::try_from(entry.name.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
        u32le(&mut output, 0x0201_4b50)?;
        u16le(&mut output, 20)?;
        u16le(&mut output, 20)?;
        u16le(&mut output, ZIP_UTF8_FLAG)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, ZIP_FIXED_DATE)?;
        u32le(&mut output, entry.crc32)?;
        u32le(&mut output, entry.size)?;
        u32le(&mut output, entry.size)?;
        u16le(&mut output, name_len)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, 0)?;
        u16le(&mut output, 0)?;
        u32le(&mut output, 0)?;
        u32le(&mut output, entry.local_offset)?;
        output.extend_from_slice(entry.name.as_bytes());
    }
    let central_size = u32::try_from(output.len())
        .map_err(|_| BundleError::ArchiveTooLarge)?
        .checked_sub(central_offset)
        .ok_or(BundleError::ArchiveTooLarge)?;
    let count = u16::try_from(central.len()).map_err(|_| BundleError::ArchiveTooLarge)?;
    u32le(&mut output, 0x0605_4b50)?;
    u16le(&mut output, 0)?;
    u16le(&mut output, 0)?;
    u16le(&mut output, count)?;
    u16le(&mut output, count)?;
    u32le(&mut output, central_size)?;
    u32le(&mut output, central_offset)?;
    u16le(&mut output, 0)?;
    Ok(output)
}

fn u16le(output: &mut Vec<u8>, value: u16) -> Result<(), BundleError> {
    output
        .write_all(&value.to_le_bytes())
        .map_err(BundleError::ArchiveIo)
}

fn u32le(output: &mut Vec<u8>, value: u32) -> Result<(), BundleError> {
    output
        .write_all(&value.to_le_bytes())
        .map_err(BundleError::ArchiveIo)
}
