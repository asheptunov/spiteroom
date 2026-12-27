//! Removes paths, photo names, emails and user names from free text.
//!
//! Where an unquoted path ends cannot be known once names contain spaces, so
//! everything from the start of a path to the end of its line is removed. The
//! text that survives is what precedes the path, what follows a closing quote,
//! an operating-system error, and a Rust source line number. A bare photo name
//! has no visible start, so it takes the text back to the previous `: ` or the
//! start of the line. Every pass walks a line once, in one direction.

use regex::{Captures, Regex, RegexBuilder};
use serde_json::Value;

use crate::RedactionContext;

/// Every RAW extension the decoder accepts, then other photo and sidecar files.
/// `tests/redaction.rs` fails if the decoder gains one that is missing here.
const PHOTO_EXTENSIONS: &str = "ari|arw|cr2|cr3|crm|crw|dcr|dcs|dng|erf|iiq|kdc|mef|mos|mrw|nef|\
    nrw|orf|ori|pef|raf|raw|rw2|rwl|srw|3fr|fff|x3f|qtk|jpg|jpeg|jpe|jxl|tif|tiff|heic|heif|hif|\
    avif|webp|png|psd|psb|mov|mp4|xmp";

/// Absolute paths of the toolchain and the operating system, which name no
/// user data and keep stack frames readable.
const SYSTEM_ROOTS: [&str; 5] = ["/rustc/", "/cargo/", "/usr/", "/System/", "/lib/"];

const PLACEHOLDERS: &str = "<(?:HOME|PATH|FILENAME|EMAIL|USER)>";

pub(crate) struct Redactor {
    usernames: Vec<Regex>,
    email: Regex,
    root: Regex,
    home: Regex,
    error_tail: Regex,
    log_prefix: Regex,
    boundary: Regex,
    photo_name: Regex,
}

impl Redactor {
    pub(crate) fn new(context: &RedactionContext) -> Self {
        let homes: String = longest_first(&context.home_directories)
            .into_iter()
            .filter(|home| home.len() > 1)
            .map(|home| format!("{}|", regex::escape(home)))
            .collect();
        let home = if homes.is_empty() {
            // Matches nothing.
            r"[^\s\S]".to_owned()
        } else {
            homes.trim_end_matches('|').to_owned()
        };
        // File and share URLs can hold spaces, so they are cut like paths. These
        // and other URLs come before drive letters, so that the `s:/`
        // inside `https://` is not read as a drive.
        let root = format!(
            r#"(?P<home>{home})|(?P<file>(?:file|smb|afp|nfs):/+)|(?P<url>[a-z][a-z0-9+.\-]+://)|(?P<win>[a-z]:[\\/]|\\\\)|(?:^|[\s=(\[{{'"`,;:|])(?:(?P<unc>//[^/\s])|(?P<unix>~[\\/]|/[^/\s"<>][^/"<>]*/))"#
        );
        Self {
            // Placeholders match first, so that a short user name such as
            // `pat` is never replaced inside `<PATH>`.
            usernames: longest_first(&context.usernames)
                .into_iter()
                .map(|name| case_insensitive(&format!("({PLACEHOLDERS})|{}", regex::escape(name))))
                .collect(),
            email: case_insensitive(r"\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b"),
            root: case_insensitive(&root),
            home: case_insensitive(&format!("^(?:{home})")),
            error_tail: case_insensitive(
                r"(?:(?P<line>\.rs(?::\d+){1,2}:?)|(?::\s[^:\\/]*)?\s\(os error \d+\))\s*$",
            ),
            log_prefix: case_insensitive(
                r"^\s*(?:\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ [+\-]\d\d:\d\d +(?:INFO|WARN|ERROR) +)?",
            ),
            boundary: case_insensitive(&format!(r":\s|{PLACEHOLDERS}")),
            photo_name: case_insensitive(&format!(
                r"\.(?:{PHOTO_EXTENSIONS})(?:[._~\-]+[\p{{L}}\p{{N}}]+)*\b"
            )),
        }
    }

    pub(crate) fn redact(&self, input: &str) -> String {
        let mut output = String::with_capacity(input.len());
        for line in input.split_inclusive('\n') {
            let body = line.trim_end_matches(['\r', '\n']);
            let redacted = self.redact_names(&self.redact_paths(body));
            output.push_str(&self.email.replace_all(&redacted, "<EMAIL>"));
            output.push_str(&line[body.len()..]);
        }
        for pattern in &self.usernames {
            let replaced = pattern.replace_all(&output, |found: &Captures| {
                found
                    .get(1)
                    .map_or("<USER>", |kept| kept.as_str())
                    .to_owned()
            });
            output = replaced.into_owned();
        }
        output
    }

    /// A JSON document, such as a saved crash capture, is redacted value by
    /// value: its escaped line breaks would otherwise join every line into one.
    pub(crate) fn redact_document(&self, input: &str) -> String {
        match serde_json::from_str::<Value>(input) {
            Ok(mut value @ (Value::Object(_) | Value::Array(_))) => {
                self.redact_value(&mut value);
                format!("{value:#}\n")
            }
            _ => self.redact(input),
        }
    }

    fn redact_value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.redact(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.redact_value(item)),
            Value::Object(fields) => fields.values_mut().for_each(|item| self.redact_value(item)),
            _ => {}
        }
    }

    fn redact_paths(&self, line: &str) -> String {
        let tail = self.error_tail.captures(line).map(|found| {
            let all = found.get(0).expect("whole match");
            // Keep only the numbers after a source file's `.rs`.
            all.start() + if found.name("line").is_some() { 3 } else { 0 }
        });
        let mut output = String::new();
        let (mut copied, mut searched) = (0, 0);
        while let Some(found) = self.root.captures_at(line, searched) {
            let (mut kind, root) = ["home", "file", "url", "win", "unc", "unix"]
                .into_iter()
                .find_map(|kind| found.name(kind).map(|root| (kind, root)))
                .expect("every alternative is named");
            let (start, mut root_end) = (root.start(), root.end());
            // The delimiter before a Unix root makes that alternative start
            // first, so a home directory there is recognised here.
            if let Some(home) = self.home.find(&line[start..]) {
                if kind == "unix" {
                    (kind, root_end) = ("home", start + home.end());
                }
            }
            searched = root_end;
            if kind == "unix" && SYSTEM_ROOTS.iter().any(|s| root.as_str().starts_with(s)) {
                continue;
            }
            let windows = matches!(kind, "win" | "unc")
                || (kind == "home" && line[start..root_end].contains(['\\', ':']));
            let quoted = line[..start].ends_with('"');
            let end = if let Some(end) = quoted.then(|| closing_quote(line, searched)).flatten() {
                end
            } else if kind == "url" {
                line[start..]
                    .find(|c: char| c.is_whitespace() || "<>\"'".contains(c))
                    .map_or(line.len(), |length| start + length)
            } else {
                // Windows names cannot contain a colon, so one followed by a
                // space starts the message.
                let colon = windows.then(|| find_colon(line, searched)).flatten();
                let kept = tail.filter(|&tail| tail >= searched);
                colon.into_iter().chain(kept).min().unwrap_or(line.len())
            };
            output.push_str(&line[copied..start]);
            output.push_str(match kind {
                "home" if end == root_end => "<HOME>",
                "home" => "<HOME>/<PATH>",
                _ => "<PATH>",
            });
            copied = end;
            searched = end;
        }
        output.push_str(&line[copied..]);
        output
    }

    fn redact_names(&self, line: &str) -> String {
        let mut output = String::new();
        let mut start = self.log_prefix.find(line).map_or(0, |prefix| prefix.end());
        output.push_str(&line[..start]);
        let base = start;
        for boundary in self.boundary.find_iter(&line[base..]) {
            let offset = base + boundary.start();
            self.redact_segment(&line[start..offset], &mut output);
            output.push_str(boundary.as_str());
            start = offset + boundary.len();
        }
        self.redact_segment(&line[start..], &mut output);
        output
    }

    /// A name closed by a quote starts at the opening quote. Any other name
    /// takes the whole segment before it.
    fn redact_segment(&self, segment: &str, output: &mut String) {
        let mut unquoted_end = 0;
        let mut quoted = Vec::new();
        let mut previous = 0;
        for name in self.photo_name.find_iter(segment) {
            let opening = segment[previous..name.start()].find('"');
            match opening {
                Some(opening) if segment[name.end()..].starts_with('"') => {
                    quoted.push((previous + opening + 1, name.end()));
                }
                _ => unquoted_end = name.end(),
            }
            previous = name.end();
        }
        let mut copied = 0;
        if unquoted_end > 0 {
            output.push_str("<FILENAME>");
            copied = unquoted_end;
        }
        for (start, end) in quoted {
            if start >= copied {
                output.push_str(&segment[copied..start]);
                output.push_str("<FILENAME>");
                copied = end;
            }
        }
        output.push_str(&segment[copied..]);
    }
}

/// The end of the quoted text starting at `from`: an unescaped quote that is
/// followed by punctuation, a space or the end of the line.
fn closing_quote(line: &str, from: usize) -> Option<usize> {
    let mut escaped = false;
    for (index, character) in line[from..].char_indices() {
        if character == '"' && !escaped {
            let after = line[from + index + 1..].chars().next();
            return after
                .is_none_or(|c| c.is_whitespace() || ":,;.)]}".contains(c))
                .then_some(from + index);
        }
        escaped = character == '\\' && !escaped;
    }
    None
}

fn find_colon(line: &str, from: usize) -> Option<usize> {
    line[from..]
        .match_indices(':')
        .map(|(index, _)| from + index)
        .find(|&index| {
            line[index + 1..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        })
}

fn longest_first(values: &[String]) -> Vec<&String> {
    let mut values: Vec<_> = values.iter().filter(|value| !value.is_empty()).collect();
    values.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    values.dedup();
    values
}

fn case_insensitive(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("static or escaped regex")
}
