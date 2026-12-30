//! Turns a release's Markdown body into a small list of blocks a UI can draw.
//!
//! Only headings, bullets, bold, inline code and code fences are understood.
//! Links and images become their text, so nothing here can be opened. Raw HTML
//! stays as literal text (comments are dropped), and anything else is plain
//! text. The body comes from the network, so its size, the block count, the
//! block length and the bullet depth are all bounded.

/// Bytes of the body that are read.
pub const MAX_BYTES: usize = 32 * 1024;
/// Most blocks kept.
pub const MAX_BLOCKS: usize = 200;
/// Most characters kept in one block.
pub const MAX_BLOCK_CHARS: usize = 1_000;
/// Deepest bullet indent; further nesting is drawn at this depth.
pub const MAX_DEPTH: u8 = 2;

/// Sections about getting the download, which the in-app installer handles.
const SKIPPED_SECTIONS: [&str; 7] = [
    "install",
    "installation",
    "installing",
    "downloads",
    "checksums",
    "sha256sums",
    "verify your download",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub code: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Heading,
    /// A list item at this indent depth.
    Bullet(u8),
    Paragraph,
    /// One line of a fenced code block.
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    pub spans: Vec<Span>,
}

impl Block {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notes {
    pub blocks: Vec<Block>,
    /// Some of the body was left out because it was too long.
    pub truncated: bool,
}

impl Notes {
    /// `None` when there is nothing to show. `version` (without a `v`) names
    /// the release, so a leading title that only repeats it is skipped.
    pub fn parse(body: &str, version: &str) -> Option<Self> {
        let mut builder = Builder::default();
        let body = builder.bounded(body);
        let body = without_comments(&body);
        let mut first = true;
        let mut fenced = false;
        for line in body.lines() {
            let line = clean(line);
            let text = line.trim();
            if text.starts_with("```") {
                builder.flush();
                fenced = !fenced;
            } else if fenced {
                builder.code(line.trim_end());
            } else if text.is_empty() || is_rule(text) {
                builder.flush();
            } else if !(std::mem::take(&mut first) && is_title(text, version)) {
                builder.line(&line);
            }
        }
        builder.finish()
    }
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    pending: Option<(Kind, String)>,
    /// Level of the heading whose section is being left out.
    skipping: Option<usize>,
    truncated: bool,
}

impl Builder {
    /// The first [`MAX_BYTES`] of `body`, cut back to a whole line.
    fn bounded(&mut self, body: &str) -> String {
        if body.len() <= MAX_BYTES {
            return body.to_owned();
        }
        self.truncated = true;
        let mut end = MAX_BYTES;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        let head = &body[..end];
        head.rfind('\n').map_or(head, |i| &head[..i]).to_owned()
    }

    fn line(&mut self, line: &str) {
        let text = line.trim();
        if let Some((level, title)) = heading(text) {
            self.flush();
            if self.skipping.is_some_and(|skipped| level > skipped) {
                return;
            }
            let name = title.trim_end_matches(':').to_lowercase();
            if SKIPPED_SECTIONS.contains(&name.as_str()) {
                self.skipping = Some(level);
                return;
            }
            self.skipping = None;
            self.push(Kind::Heading, title);
        } else if self.skipping.is_some() {
        } else if let Some(item) = bullet(text) {
            self.flush();
            let indent = line.len() - line.trim_start().len();
            let depth = (indent / 2).min(MAX_DEPTH.into()) as u8;
            self.pending = Some((Kind::Bullet(depth), item.to_owned()));
        } else {
            let text = text.trim_start_matches('>').trim_start();
            match &mut self.pending {
                // Stop collecting once the block is over length; `push` cuts it.
                Some((_, pending)) if pending.len() > MAX_BLOCK_CHARS * 4 => {
                    self.truncated = true;
                }
                Some((_, pending)) => {
                    pending.push(' ');
                    pending.push_str(text);
                }
                None => self.pending = Some((Kind::Paragraph, text.to_owned())),
            }
        }
    }

    fn code(&mut self, line: &str) {
        if self.skipping.is_none() && !line.is_empty() {
            self.push(Kind::Code, line);
        }
    }

    fn flush(&mut self) {
        if let Some((kind, text)) = self.pending.take() {
            self.push(kind, &text);
        }
    }

    fn push(&mut self, kind: Kind, text: &str) {
        if self.blocks.len() >= MAX_BLOCKS {
            self.truncated = true;
            return;
        }
        let mut text: String = text.chars().take(MAX_BLOCK_CHARS + 1).collect();
        if text.chars().count() > MAX_BLOCK_CHARS {
            self.truncated = true;
            text.pop();
            text.push('…');
        }
        let spans = if kind == Kind::Code {
            vec![Span {
                text,
                bold: false,
                code: true,
            }]
        } else {
            inline(&text)
        };
        if !spans.is_empty() {
            self.blocks.push(Block { kind, spans });
        }
    }

    fn finish(mut self) -> Option<Notes> {
        self.flush();
        // A heading with nothing under it says nothing.
        while self.blocks.last().is_some_and(|b| b.kind == Kind::Heading) {
            self.blocks.pop();
        }
        (!self.blocks.is_empty()).then_some(Notes {
            blocks: self.blocks,
            truncated: self.truncated,
        })
    }
}

/// Drops control characters and the bidirectional overrides that can make text
/// read differently from what it says.
fn clean(line: &str) -> String {
    line.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect()
}

fn without_comments(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = rest[start + 4..]
            .find("-->")
            .map_or("", |end| &rest[start + 4 + end + 3..]);
    }
    out.push_str(rest);
    out
}

fn is_rule(text: &str) -> bool {
    text.len() >= 3
        && ['-', '*', '_']
            .iter()
            .any(|&m| text.chars().all(|c| c == m))
}

fn heading(text: &str) -> Option<(usize, &str)> {
    let level = text.len() - text.trim_start_matches('#').len();
    let rest = &text[level..];
    ((1..=6).contains(&level) && rest.starts_with(' '))
        .then(|| (level, rest.trim().trim_end_matches('#').trim_end()))
}

fn bullet(text: &str) -> Option<&str> {
    ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| text.strip_prefix(marker))
        .map(str::trim_start)
}

/// "Spiteroom 0.6.0", "## v0.6.0", "[0.6.0] - 2026-12-26" and the like.
fn is_title(text: &str, version: &str) -> bool {
    let text = text.trim_start_matches('#').trim_start();
    let text = text
        .strip_prefix(concat!(env!("RPE_BRAND_DISPLAY_NAME"), " "))
        .unwrap_or(text);
    let text = text.trim_start_matches(['[', 'v']);
    !version.is_empty()
        && text.strip_prefix(version).is_some_and(|rest| {
            rest.is_empty() || (rest.starts_with([' ', ']']) && rest.len() <= 24)
        })
}

/// Splits one block into plain, bold and code runs.
fn inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut bold = None;
    let mut i = 0;
    let flush = |run: &mut String, bold: bool, spans: &mut Vec<Span>| {
        if !run.is_empty() {
            spans.push(Span {
                text: std::mem::take(run),
                bold,
                code: false,
            });
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\\' && next.is_some_and(|n| n.is_ascii_punctuation()) {
            run.extend(next);
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some(end) = find(&chars, i + 1, '`') {
                flush(&mut run, bold.is_some(), &mut spans);
                spans.push(Span {
                    text: chars[i + 1..end].iter().collect(),
                    bold: bold.is_some(),
                    code: true,
                });
                i = end + 1;
                continue;
            }
        }
        if matches!(c, '*' | '_') && next == Some(c) {
            let closes = bold == Some(c);
            // `a__b` is part of a name, and a marker with no partner is text.
            let opens = bold.is_none()
                && !(i > 0 && chars[i - 1].is_alphanumeric() && c == '_')
                && chars[i + 2..].windows(2).any(|w| w == [c, c]);
            if closes || opens {
                flush(&mut run, bold.is_some(), &mut spans);
                bold = opens.then_some(c);
                i += 2;
                continue;
            }
        }
        let image = c == '!' && next == Some('[');
        if c == '[' || image {
            if let Some((label, end)) = link(&chars, i + usize::from(image)) {
                run.push_str(&label.replace("**", "").replace('`', ""));
                i = end;
                continue;
            }
        }
        if c == '<' {
            if let Some(end) = find(&chars, i + 1, '>') {
                let url: String = chars[i + 1..end].iter().collect();
                if url.starts_with("https://") || url.starts_with("http://") {
                    run.push_str(&url);
                    i = end + 1;
                    continue;
                }
            }
        }
        run.push(c);
        i += 1;
    }
    flush(&mut run, bold.is_some(), &mut spans);
    spans
}

fn find(chars: &[char], from: usize, wanted: char) -> Option<usize> {
    chars
        .get(from..)?
        .iter()
        .position(|&c| c == wanted)
        .map(|i| i + from)
}

/// The text of `[text](target)` starting at `open`, and where it ends.
fn link(chars: &[char], open: usize) -> Option<(String, usize)> {
    let close = find(chars, open + 1, ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let mut depth = 0;
    for (i, &c) in chars.iter().enumerate().skip(close + 1) {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some((chars[open + 1..close].iter().collect(), i + 1));
        }
    }
    None
}

#[cfg(test)]
#[path = "notes_tests.rs"]
mod tests;
