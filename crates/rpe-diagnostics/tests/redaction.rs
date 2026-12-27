use rpe_diagnostics::{
    redact_text, BundleBuilder, BundleInput, Fact, RedactionContext, SectionName,
};

/// Words that appear only inside made-up paths and photo names.
const PRIVATE: &[&str] = &[
    "Quillon", "Marigold", "Vexley", "Bramble", "Oriole", "Zoë", "Ünal", "Kestrel", "Tansy",
];

fn context() -> RedactionContext {
    RedactionContext {
        home_directories: vec![r"C:\Users\pat".into(), "/Users/pat".into()],
        usernames: vec!["pat".into()],
    }
}

fn redact(input: &str) -> String {
    redact_text(input, &context())
}

fn assert_clean(input: &str, output: &str) {
    for word in PRIVATE {
        assert!(
            !output.contains(word),
            "leaked {word}: {input:?} -> {output:?}"
        );
    }
    assert_eq!(redact(output), output, "not idempotent for {input:?}");
}

const PATHS: &[&str] = &[
    r"D:\Quillon\Marigold Vexley\Bramble 1.ARW",
    r"d:\Quillon Marigold\Vexley Bramble",
    r"\\Quillon\Marigold Vexley\Bramble Oriole.cr3",
    r"\\?\D:\Quillon Marigold\Vexley.nef",
    r"\\?\UNC\Quillon\Marigold Vexley\Bramble",
    r"D:\\Quillon Marigold\\Vexley Bramble\\Oriole 2.dng",
    "D:/Quillon Marigold/Vexley Bramble",
    "//Quillon/Marigold Vexley/Bramble",
    "/Volumes/Quillon Card/Marigold Vexley/a.cr3",
    "/Users/quillon/Marigold Vexley",
    "/Users/pat/Marigold Vexley/Bramble Oriole.jpg",
    r"C:\Users\pat\Marigold Vexley\Bramble Oriole",
    r"C:\Users\pat Quillon\Marigold",
    "/home/quillon/Marigold Vexley",
    "/media/quillon/Marigold Vexley",
    "/Quillon Marigold/Vexley Bramble",
    "/data/Quillon Marigold/Vexley",
    "~/Quillon Marigold/Vexley",
    "file:///D:/Quillon Marigold/Vexley",
    "smb://Quillon/Marigold Vexley/Bramble",
    "file:///Volumes/Quillon Marigold/Vexley",
    r"D:\Quillon (Marigold), Vexley's\Zoë Ünal.final.v2.jpg",
    "/Volumes/Quillon (Marigold), Vexley's/Zoë Ünal, Kestrel",
    "/Volumes/Quillon: Marigold/Vexley",
    r#"/Volumes/Quillon "Marigold" Vexley/Bramble"#,
];

#[test]
fn no_word_of_a_path_survives_quoted_or_not() {
    for path in PATHS {
        for input in [
            format!("open failed: {path}"),
            format!("open failed: \"{path}\""),
            format!("open failed: '{path}'"),
            format!("open failed: `{path}`"),
            format!("open failed: {path}: os error 2"),
            format!("open failed: {path}: The system cannot find the file. (os error 2)"),
            format!("open failed: path={path}, retrying"),
            format!("open failed: {path} -> {path}"),
            format!("open failed: \"{path}\" and {path}\r\nnext line {path}\n"),
            format!("open failed: {path:?}"),
        ] {
            let output = redact(&input);
            assert_clean(&input, &output);
            assert!(
                output.starts_with("open failed: "),
                "{input:?} -> {output:?}"
            );
        }
    }
}

#[test]
fn useful_text_around_a_path_is_kept() {
    for (input, expected) in [
        (
            r"open D:\Quillon Marigold\a.arw: denied",
            "open <PATH>: denied",
        ),
        (
            "read /Volumes/Quillon Card/a.cr3: No such file or directory (os error 2)",
            "read <PATH>: No such file or directory (os error 2)",
        ),
        (
            "read \"/Volumes/Quillon Card/a.cr3\" failed",
            "read \"<PATH>\" failed",
        ),
        (
            r"at C:\Users\pat\Marigold Vexley\src\lib.rs:12:5",
            "at <HOME>/<PATH>:12:5",
        ),
        ("home is /Users/pat", "home is <HOME>"),
        (
            r"panicked at D:\Quillon Marigold\src\lib.rs:12:5:",
            "panicked at <PATH>:12:5:",
        ),
        (
            "user pat opened /Volumes/Quillon",
            "user <USER> opened <PATH>",
        ),
        (
            "GET https://example.test/a/b returned 503",
            "GET <PATH> returned 503",
        ),
    ] {
        assert_eq!(redact(input), expected, "{input:?}");
    }
}

#[test]
fn stack_frames_and_source_locations_stay_readable() {
    let trace = concat!(
        "   3: rpe_core::raw::decode\n",
        "             at ./crates/rpe-core/src/raw.rs:12:5\n",
        "             at crates\\rpe-core\\src\\raw.rs:12\n",
        "   4: core::ops::function::FnOnce::call_once\n",
        "             at /rustc/0123abcd/library/core/src/ops/function.rs:250:5\n",
        "   5: <rpe_gui::app::App as eframe::App>::update\n",
        "   6: start_thread (/usr/lib/libc.so.6)\n",
        "index out of bounds: the len is 3 but the index is 7\n",
    );
    assert_eq!(redact(trace), trace);
}

#[test]
fn a_bare_photo_name_with_several_words_is_removed() {
    for name in [
        "Quillon Marigold 3.jpg",
        "Quillon's (Marigold), Vexley.Bramble.final.ARW",
        "Zoë Ünal Kestrel.CR3",
        "Quillon \"Marigold\" Vexley.dng",
        "Quillon Marigold.arw.xmp",
        "Quillon Marigold.jpg_original",
        r"Vexley Bramble\Quillon Marigold.tif",
        "Vexley Bramble/Quillon Marigold.tif",
    ] {
        for input in [
            format!("bad file {name}"),
            format!("cannot decode: {name}: unsupported"),
            format!("cannot decode \"{name}\" now"),
            format!("cannot decode '{name}' now"),
            format!("{name} and {name} differ"),
            format!("2026-01-02 03:04:05.678 +00:00 ERROR skipped {name}"),
        ] {
            assert_clean(&input, &redact(&input));
        }
    }
    assert_eq!(
        redact("2026-01-02 03:04:05.678 +00:00 ERROR skipped Quillon Marigold.jpg"),
        "2026-01-02 03:04:05.678 +00:00 ERROR <FILENAME>"
    );
    assert_eq!(
        redact("cannot decode \"Quillon Marigold.jpg\" now"),
        "cannot decode \"<FILENAME>\" now"
    );
}

#[test]
fn every_supported_extension_is_recognised() {
    let other = [
        "jpg", "jpeg", "jpe", "jxl", "tif", "tiff", "heic", "heif", "hif", "avif", "webp", "png",
        "psd", "psb", "mov", "mp4", "xmp",
    ];
    for extension in rawler::decoders::supported_extensions()
        .iter()
        .chain(other.iter())
    {
        for extension in [extension.to_lowercase(), extension.to_uppercase()] {
            let input = format!("bad file Quillon Marigold.{extension}");
            assert_eq!(redact(&input), "<FILENAME>", "{input}");
        }
    }
}

#[test]
fn diagnostic_file_redacts_a_saved_crash_capture_line_by_line() {
    let capture = serde_json::json!({
        "panic_message": "open D:\\Quillon Marigold\\Vexley 1.ARW: denied",
        "location": "crates/rpe-core/src/raw.rs:12",
        "backtrace": "0: a\n  at /Volumes/Quillon Card/Marigold.rs\n1: rpe_core::raw::decode\n",
    });
    let input = BundleInput {
        app: Fact::omitted("none"),
        system: Fact::omitted("none"),
        renderer: Fact::omitted("could not open /Volumes/Quillon Marigold/x"),
        catalog: Fact::omitted("none"),
        settings: Fact::omitted("none"),
        recent_app_log: Fact::available(
            b"import failed: /Volumes/Quillon Card/Marigold Vexley\ndone\n".to_vec(),
        ),
        panic_backtrace: Fact::available(serde_json::to_vec_pretty(&capture).unwrap()),
        redaction: context(),
    };
    let preview = BundleBuilder::default().preview(&input).unwrap();
    let section = |name| {
        preview
            .sections
            .iter()
            .find(|section| section.name == name)
            .unwrap()
    };
    let panic = section(SectionName::PanicBacktrace)
        .contents
        .as_deref()
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(panic).unwrap();
    assert_eq!(parsed["panic_message"], "open <PATH>: denied");
    assert_eq!(parsed["location"], "crates/rpe-core/src/raw.rs:12");
    assert_eq!(
        parsed["backtrace"],
        "0: a\n  at <PATH>\n1: rpe_core::raw::decode\n"
    );
    assert_eq!(
        section(SectionName::RecentAppLog).contents.as_deref(),
        Some("import failed: <PATH>\ndone\n")
    );
    let archive = BundleBuilder::default().build(&input).unwrap();
    let archive = String::from_utf8_lossy(&archive);
    for word in PRIVATE {
        assert!(!archive.contains(word), "leaked {word}");
    }
}

#[test]
fn long_hostile_lines_finish_quickly() {
    let started = std::time::Instant::now();
    for unit in [
        r"D:\a: ",
        "\"D:\\",
        "/a ",
        " /a",
        "a.jpg ",
        "a.jpg: ",
        "\"a.jpg\" ",
        "file://",
        "\\",
        "a",
        ": ",
        ".rs:1",
        " (os error 1)",
    ] {
        let input = unit.repeat(200_000 / unit.len());
        redact(&input);
    }
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}
