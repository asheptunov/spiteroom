//! The newest part of an application log, small enough to go with a report.
//!
//! Quoted text is removed as well as what every diagnostic removes: the log
//! quotes the names people give to folders and Develop versions.

use std::sync::LazyLock;

use regex::Regex;

use crate::{redact_text, RedactionContext};

/// The newest whole lines of `log`, redacted, in at most `max_bytes`. `cut`
/// says that `log` starts partway through a file, so its first line may hold
/// the rest of a path that no longer looks like one. `None` when nothing is
/// left.
pub fn log_excerpt(
    log: &[u8],
    cut: bool,
    redaction: &RedactionContext,
    max_bytes: usize,
) -> Option<String> {
    let text = String::from_utf8_lossy(log);
    let text = if cut { text.split_once('\n')?.1 } else { &text };
    let text = unquote(&redact_text(text, redaction));
    let text = newest_lines(text.trim(), max_bytes);
    (!text.is_empty()).then(|| text.to_owned())
}

fn unquote(text: &str) -> String {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("\"[^\"\n]*\"|\u{201c}[^\u{201d}\n]*\u{201d}").expect("a valid pattern")
    });
    QUOTED.replace_all(text, "<NAME>").into_owned()
}

fn newest_lines(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    if text.as_bytes()[start - 1] == b'\n' {
        return &text[start..];
    }
    text[start..].split_once('\n').map_or("", |(_, rest)| rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redaction() -> RedactionContext {
        RedactionContext {
            home_directories: vec![r"C:\Users\alex".into(), "/Users/alex".into()],
            usernames: vec!["alex".into()],
        }
    }

    fn read(text: &str, max: usize) -> Option<String> {
        log_excerpt(text.as_bytes(), false, &redaction(), max)
    }

    #[test]
    fn names_paths_and_addresses_are_removed_and_the_errors_stay() {
        let text = read(
            "2026-01-02 03:04:05.678 -08:00 INFO  opened catalog: C:\\Users\\alex\\Smith.rpedb\n\
             2026-01-02 03:04:06.678 -08:00 WARN  preview render failed for /Users/alex/Beach day/IMG_1.CR3: no space (os error 28)\n\
             2026-01-02 03:04:07.678 -08:00 INFO  Created Develop version \"Smith wedding\".\n\
             2026-01-02 03:04:08.678 -08:00 INFO  Removed \u{201c}Beach day\u{201d} from the catalog\n\
             2026-01-02 03:04:09.678 -08:00 ERROR sync failed for alex@example.com\n",
            4096,
        )
        .unwrap();
        for private in ["alex", "Smith", "Beach", "IMG_1", "example.com"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        for useful in [
            "2026-01-02 03:04:05.678",
            "preview render failed",
            "(os error 28)",
            "Created Develop version <NAME>.",
            "ERROR sync failed",
        ] {
            assert!(text.contains(useful), "{useful} not in {text}");
        }
    }

    #[test]
    fn a_long_log_keeps_its_newest_whole_lines() {
        let line = |n: usize| format!("2026-01-02 03:04:05.678 -08:00 INFO  é line {n:06}\n");
        let log: String = (0..9000).map(line).collect();
        for max in 1000..1100 {
            let text = read(&log, max).unwrap();
            assert!(text.len() <= max);
            assert!(text.ends_with("line 008999"), "{text}");
            assert!(text.lines().all(|l| l.starts_with("2026")), "{text}");
        }
    }

    #[test]
    fn an_empty_log_is_left_out() {
        assert_eq!(read(" \n", 4096), None);
        assert_eq!(read("one line that cannot fit", 10), None);
    }

    #[test]
    fn a_cut_first_line_is_left_out() {
        let text = b"ex/Private album/IMG\nsecond\n";
        let kept = log_excerpt(text, true, &redaction(), 4096);
        assert_eq!(kept.as_deref(), Some("second"));
        assert_eq!(log_excerpt(b"ex/Private", true, &redaction(), 4096), None);
    }
}
