use std::collections::BTreeMap;
use std::path::Path;

use rpe_diagnostics::{
    write_bundle, AppFacts, BundleBuilder, BundleError, BundleInput, BundleManifest, BundlePolicy,
    CatalogFacts, Fact, RedactionContext, RendererFacts, SanitizedSettings, SectionName,
    SystemFacts, DEFAULT_MAX_ENTRY_COUNT, DEFAULT_MAX_LOG_BYTES, DEFAULT_MAX_SECTION_BYTES,
    DEFAULT_MAX_TOTAL_BYTES,
};
use sha2::{Digest, Sha256};

fn sample_input() -> BundleInput {
    BundleInput {
        app: Fact::available(AppFacts {
            version: "0.2.0".into(),
            build_sha: "0123456789abcdef".into(),
        }),
        system: Fact::available(SystemFacts {
            platform: "windows".into(),
            architecture: "x86_64".into(),
        }),
        renderer: Fact::available(RendererFacts {
            renderer: "wgpu".into(),
            gpu: "Synthetic GPU".into(),
        }),
        catalog: Fact::available(CatalogFacts { schema_version: 7 }),
        settings: Fact::available(SanitizedSettings {
            auto_check_updates: true,
            update_channel: "stable".into(),
            clip_overlay_flash: false,
        }),
        recent_app_log: Fact::available(b"startup complete\n".to_vec()),
        panic_backtrace: Fact::available(b"synthetic backtrace\n".to_vec()),
        redaction: RedactionContext::default(),
    }
}

fn mostly_omitted(panic: Vec<u8>) -> BundleInput {
    BundleInput {
        app: Fact::omitted("not available"),
        system: Fact::omitted("not available"),
        renderer: Fact::omitted("not available"),
        catalog: Fact::omitted("not available"),
        settings: Fact::omitted("not available"),
        recent_app_log: Fact::omitted("not available"),
        panic_backtrace: Fact::available(panic),
        redaction: RedactionContext::default(),
    }
}

#[derive(Debug)]
struct ArchiveEntry {
    contents: Vec<u8>,
    crc32: u32,
    time: u16,
    date: u16,
}

fn archive_entries(bytes: &[u8]) -> BTreeMap<String, ArchiveEntry> {
    let mut cursor = 0usize;
    let mut entries = BTreeMap::new();
    while read_u32(bytes, cursor) == 0x0403_4b50 {
        assert_eq!(read_u16(bytes, cursor + 8), 0, "entries must be stored");
        let time = read_u16(bytes, cursor + 10);
        let date = read_u16(bytes, cursor + 12);
        let crc32 = read_u32(bytes, cursor + 14);
        let compressed = read_u32(bytes, cursor + 18) as usize;
        let uncompressed = read_u32(bytes, cursor + 22) as usize;
        assert_eq!(compressed, uncompressed);
        let name_len = read_u16(bytes, cursor + 26) as usize;
        let extra_len = read_u16(bytes, cursor + 28) as usize;
        let name_start = cursor + 30;
        let data_start = name_start + name_len + extra_len;
        let name = std::str::from_utf8(&bytes[name_start..name_start + name_len])
            .unwrap()
            .to_owned();
        let contents = bytes[data_start..data_start + uncompressed].to_vec();
        assert_eq!(crc32fast::hash(&contents), crc32);
        assert!(
            entries
                .insert(
                    name,
                    ArchiveEntry {
                        contents,
                        crc32,
                        time,
                        date,
                    },
                )
                .is_none(),
            "duplicate archive name"
        );
        cursor = data_start + uncompressed;
    }
    assert_eq!(read_u32(bytes, cursor), 0x0201_4b50);
    entries
}

fn archive_names_in_order(bytes: &[u8]) -> Vec<String> {
    let mut cursor = 0usize;
    let mut names = Vec::new();
    while read_u32(bytes, cursor) == 0x0403_4b50 {
        let compressed = read_u32(bytes, cursor + 18) as usize;
        let name_len = read_u16(bytes, cursor + 26) as usize;
        let extra_len = read_u16(bytes, cursor + 28) as usize;
        let name_start = cursor + 30;
        let data_start = name_start + name_len + extra_len;
        names.push(
            std::str::from_utf8(&bytes[name_start..name_start + name_len])
                .unwrap()
                .to_owned(),
        );
        cursor = data_start + compressed;
    }
    names
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn manifest(entries: &BTreeMap<String, ArchiveEntry>) -> BundleManifest {
    serde_json::from_slice(&entries["manifest.json"].contents).unwrap()
}

#[test]
fn default_policy_pins_the_privacy_budget() {
    assert_eq!(BundlePolicy::default().max_log_bytes, DEFAULT_MAX_LOG_BYTES);
    assert_eq!(
        BundlePolicy::default().max_section_bytes,
        DEFAULT_MAX_SECTION_BYTES
    );
    assert_eq!(
        BundlePolicy::default().max_total_uncompressed_bytes,
        DEFAULT_MAX_TOTAL_BYTES
    );
    assert_eq!(
        BundlePolicy::default().max_entry_count,
        DEFAULT_MAX_ENTRY_COUNT
    );
}

#[test]
fn identical_input_produces_identical_lexical_fixed_time_zip_bytes() {
    let builder = BundleBuilder::default();
    let first = builder.build(&sample_input()).unwrap();
    let second = builder.build(&sample_input()).unwrap();
    assert_eq!(first, second);

    let names = archive_names_in_order(&first);
    let entries = archive_entries(&first);
    assert_eq!(
        names,
        [
            "app.json",
            "catalog.json",
            "manifest.json",
            "panic.txt",
            "recent-app-log.txt",
            "renderer.json",
            "settings.json",
            "system.json",
        ]
    );
    assert!(entries.values().all(|entry| entry.time == 0));
    assert!(entries.values().all(|entry| entry.date == 33));
    assert!(entries.values().all(|entry| entry.crc32 != 0));
}

#[test]
fn manifest_hashes_lengths_and_total_match_exact_entry_bytes() {
    let entries = archive_entries(&BundleBuilder::default().build(&sample_input()).unwrap());
    let manifest = manifest(&entries);
    assert_eq!(manifest.bundle_schema_version, 1);
    assert_eq!(manifest.app_version.as_deref(), Some("0.2.0"));
    assert_eq!(manifest.build_sha.as_deref(), Some("0123456789abcdef"));
    assert_eq!(manifest.platform.as_deref(), Some("windows"));
    assert_eq!(manifest.architecture.as_deref(), Some("x86_64"));
    assert_eq!(manifest.entries.len(), 7);

    let mut total = 0usize;
    for described in &manifest.entries {
        let actual = &entries[&described.name].contents;
        assert_eq!(described.uncompressed_bytes, actual.len());
        assert_eq!(described.sha256, format!("{:x}", Sha256::digest(actual)));
        total += actual.len();
    }
    assert_eq!(manifest.total_uncompressed_bytes, total);
    assert!(!manifest
        .entries
        .iter()
        .any(|entry| entry.name == "manifest.json"));
}

#[test]
fn manifest_matches_reviewable_golden_fixture() {
    let entries = archive_entries(&BundleBuilder::default().build(&sample_input()).unwrap());
    let golden = include_str!("fixtures/manifest.json").replace("\r\n", "\n");
    assert_eq!(
        std::str::from_utf8(&entries["manifest.json"].contents).unwrap(),
        golden
    );
}

#[test]
fn redacts_windows_macos_linux_homes_users_emails_paths_and_filenames() {
    let mut input = sample_input();
    input.redaction = RedactionContext {
        home_directories: vec![
            r"C:\Users\Alice".into(),
            "/Users/alice".into(),
            "/home/alice".into(),
        ],
        usernames: vec!["Alice".into(), "alice".into()],
    };
    input.recent_app_log = Fact::available(
        concat!(
            "user Alice alice@example.test\n",
            "win C:\\Users\\Alice\\Pictures\\secret.ARW\n",
            "mac /Users/alice/Pictures/private.dng\n",
            "linux /home/alice/photos/portrait.jpg\n",
            "other /var/tmp/export/hidden.nef and loose.cr3\n",
            "bad file lonely.orf\n",
            "quoted \"C:\\Photo Trips\\trip one.raw\"\n",
        )
        .as_bytes()
        .to_vec(),
    );
    let preview = BundleBuilder::default().preview(&input).unwrap();
    let log = preview
        .sections
        .iter()
        .find(|section| section.name == SectionName::RecentAppLog)
        .unwrap()
        .contents
        .as_deref()
        .unwrap();
    for secret in [
        "Alice",
        "alice",
        "example.test",
        "secret.ARW",
        "private.dng",
        "portrait.jpg",
        "hidden.nef",
        "loose.cr3",
        "lonely.orf",
        "Photo Trips",
    ] {
        assert!(!log.contains(secret), "leaked {secret}: {log}");
    }
    assert!(log.contains("<USER>"));
    assert!(log.contains("<EMAIL>"));
    assert!(log.contains("<HOME>/<PATH>"));
    assert!(log.contains("<PATH>"));
    assert!(log.contains("<FILENAME>"));
}

#[test]
fn malformed_utf8_is_lossy_not_panicking_or_leaking_adjacent_path() {
    let mut input = sample_input();
    input.recent_app_log = Fact::available(
        [
            &[0xff, 0xfe][..],
            b" /tmp/private/file.raw user@example.test",
        ]
        .concat(),
    );
    let preview = BundleBuilder::default().preview(&input).unwrap();
    let log = preview.sections[3].contents.as_deref().unwrap();
    assert!(log.contains('\u{fffd}'));
    assert!(!log.contains("private"));
    assert!(!log.contains("example.test"));
}

#[test]
fn log_redaction_happens_before_newest_utf8_tail_is_kept() {
    let mut input = sample_input();
    input.recent_app_log = Fact::available(b"OLD-123-newest".to_vec());
    let builder = BundleBuilder::new(BundlePolicy {
        max_log_bytes: 6,
        ..BundlePolicy::default()
    });
    let preview = builder.preview(&input).unwrap();
    assert_eq!(preview.sections[3].contents.as_deref(), Some("newest"));

    input.recent_app_log = Fact::available("old-💥new".as_bytes().to_vec());
    let preview = builder.preview(&input).unwrap();
    let tail = preview.sections[3].contents.as_deref().unwrap();
    assert!(tail.is_char_boundary(0));
    assert!(tail.len() <= 6);

    input.redaction = RedactionContext {
        home_directories: vec![r"C:\Users\Alice".into()],
        usernames: vec!["Alice".into()],
    };
    input.recent_app_log = Fact::available(br"prefix-prefix-C:\Users\Alice\secret.raw".to_vec());
    let builder = BundleBuilder::new(BundlePolicy {
        max_log_bytes: 14,
        ..BundlePolicy::default()
    });
    let tail = builder.preview(&input).unwrap().sections[3]
        .contents
        .clone()
        .unwrap();
    assert!(
        !tail.contains("Alice"),
        "truncate-before-redact leaked: {tail}"
    );
}

#[test]
fn omitted_facts_and_reasons_are_explicit_and_redacted() {
    let mut input = sample_input();
    input.renderer = Fact::omitted("GPU probe failed for Alice at /Users/Alice/device.json");
    input.redaction = RedactionContext {
        home_directories: vec!["/Users/Alice".into()],
        usernames: vec!["Alice".into()],
    };
    let preview = BundleBuilder::default().preview(&input).unwrap();
    let renderer = preview
        .sections
        .iter()
        .find(|section| section.name == SectionName::Renderer)
        .unwrap();
    assert!(!renderer.included_by_default);
    assert_eq!(renderer.uncompressed_bytes, None);
    assert!(!renderer
        .omitted_reason
        .as_deref()
        .unwrap()
        .contains("Alice"));

    let entries = archive_entries(&BundleBuilder::default().build(&input).unwrap());
    assert!(!entries.contains_key("renderer.json"));
    let manifest = manifest(&entries);
    let omission = manifest
        .omitted_sections
        .iter()
        .find(|item| item.name == "renderer.json")
        .unwrap();
    assert!(omission.reason.contains("<USER>") || omission.reason.contains("<HOME>"));
}

#[test]
fn selected_sections_define_the_exact_export_and_omissions() {
    let input = sample_input();
    let builder = BundleBuilder::default();
    let mut selected = builder.preview(&input).unwrap().included_sections();
    selected.remove(&SectionName::Settings);
    let entries = archive_entries(&builder.build_selected(&input, &selected).unwrap());
    assert!(!entries.contains_key("settings.json"));
    let manifest = manifest(&entries);
    assert!(manifest
        .omitted_sections
        .iter()
        .any(|item| item.name == "settings.json" && item.reason == "excluded by user"));
}

#[test]
fn section_limit_accepts_n_minus_one_and_n_but_rejects_n_plus_one() {
    for length in [DEFAULT_MAX_SECTION_BYTES - 1, DEFAULT_MAX_SECTION_BYTES] {
        BundleBuilder::default()
            .build(&mostly_omitted(vec![b'x'; length]))
            .unwrap();
    }
    let error = BundleBuilder::default()
        .build(&mostly_omitted(vec![b'x'; DEFAULT_MAX_SECTION_BYTES + 1]))
        .unwrap_err();
    assert!(matches!(
        error,
        BundleError::SectionTooLarge {
            section: SectionName::PanicBacktrace,
            actual,
            limit: DEFAULT_MAX_SECTION_BYTES,
        } if actual == DEFAULT_MAX_SECTION_BYTES + 1
    ));
}

#[test]
fn total_limit_accepts_exact_boundary_and_rejects_one_byte_less() {
    let input = sample_input();
    let actual = BundleBuilder::new(BundlePolicy {
        max_log_bytes: usize::MAX,
        max_section_bytes: usize::MAX,
        max_total_uncompressed_bytes: usize::MAX,
        max_entry_count: usize::MAX,
    })
    .preview(&input)
    .unwrap()
    .total_uncompressed_bytes;
    for limit in [actual, actual + 1] {
        BundleBuilder::new(BundlePolicy {
            max_total_uncompressed_bytes: limit,
            ..BundlePolicy::default()
        })
        .build(&input)
        .unwrap();
    }
    let error = BundleBuilder::new(BundlePolicy {
        max_total_uncompressed_bytes: actual - 1,
        ..BundlePolicy::default()
    })
    .build(&input)
    .unwrap_err();
    assert!(matches!(
        error,
        BundleError::BundleTooLarge { actual: found, limit } if found == actual && limit == actual - 1
    ));
}

#[test]
fn entry_count_limit_includes_manifest_at_n_minus_one_n_and_n_plus_one() {
    let input = sample_input();
    let actual = 8;
    for limit in [actual, actual + 1] {
        BundleBuilder::new(BundlePolicy {
            max_entry_count: limit,
            ..BundlePolicy::default()
        })
        .build(&input)
        .unwrap();
    }
    let error = BundleBuilder::new(BundlePolicy {
        max_entry_count: actual - 1,
        ..BundlePolicy::default()
    })
    .build(&input)
    .unwrap_err();
    assert!(matches!(
        error,
        BundleError::TooManyEntries {
            actual: 8,
            limit: 7
        }
    ));
}

#[test]
fn atomic_writer_creates_parents_and_replaces_only_with_complete_bytes() {
    let root = tempfile::tempdir().unwrap();
    let destination = root
        .path()
        .join("nested")
        .join("support.spiteroom-diagnostics.zip");
    write_bundle(&destination, b"first complete archive").unwrap();
    assert_eq!(
        std::fs::read(&destination).unwrap(),
        b"first complete archive"
    );
    write_bundle(&destination, b"replacement complete archive").unwrap();
    assert_eq!(
        std::fs::read(&destination).unwrap(),
        b"replacement complete archive"
    );
    assert_eq!(
        std::fs::read_dir(destination.parent().unwrap())
            .unwrap()
            .count(),
        1,
        "temporary sibling must be gone"
    );
}

#[test]
fn failed_export_leaves_no_partial_file_or_temporary_sibling() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("already-a-directory");
    std::fs::create_dir(&destination).unwrap();
    assert!(write_bundle(&destination, b"must not replace a directory").is_err());
    assert!(destination.is_dir());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    assert!(write_bundle(Path::new("no-parent.zip"), b"bytes").is_err());
}

#[test]
fn write_bundle_roundtrips_with_branded_default_filename() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join(env!("RPE_BRAND_DIAGNOSTICS_DEFAULT_NAME"));
    write_bundle(&destination, b"ok").unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), b"ok");
}
