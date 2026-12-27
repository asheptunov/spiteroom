use super::*;

fn parse(body: &str) -> Notes {
    Notes::parse(body, "0.6.0").expect("something to show")
}

fn lines(notes: &Notes) -> Vec<(Kind, String)> {
    notes.blocks.iter().map(|b| (b.kind, b.text())).collect()
}

#[test]
fn the_published_shape_skips_the_repeated_title() {
    let body = "Spiteroom 0.6.0\r\n\r\n### Added\r\n\r\n- Develop: One.\r\n- Library: Two.\r\n\r\n### Known limitations\r\n\r\n- Installation: Windows may warn.\r\n";
    assert_eq!(
        lines(&parse(body)),
        [
            (Kind::Heading, "Added".into()),
            (Kind::Bullet(0), "Develop: One.".into()),
            (Kind::Bullet(0), "Library: Two.".into()),
            (Kind::Heading, "Known limitations".into()),
            (Kind::Bullet(0), "Installation: Windows may warn.".into()),
        ]
    );
}

#[test]
fn title_variants_are_skipped_and_other_first_lines_kept() {
    for title in [
        "0.6.0",
        "v0.6.0",
        "## [0.6.0] - 2026-12-26",
        "# Spiteroom v0.6.0",
    ] {
        assert_eq!(
            lines(&parse(&format!("{title}\nReal text"))),
            [(Kind::Paragraph, "Real text".into())],
            "{title}"
        );
    }
    for first in ["0.6.01 is different", "Fixes a crash since 0.6.0"] {
        assert_eq!(parse(first).blocks[0].text(), first);
    }
}

#[test]
fn empty_and_title_only_bodies_show_nothing() {
    for body in [
        "",
        "  \n\n",
        "Spiteroom 0.6.0\n",
        "<!-- hidden -->",
        "## Added\n",
    ] {
        assert_eq!(Notes::parse(body, "0.6.0"), None, "{body:?}");
    }
}

#[test]
fn download_sections_are_left_out() {
    let body = "### Fixed\n- A.\n### Installation\nRun the installer.\n#### Windows\n- x\n## Checksums\n```\nabc  file\n```\n## Changed\n- B.";
    assert_eq!(
        lines(&parse(body)),
        [
            (Kind::Heading, "Fixed".into()),
            (Kind::Bullet(0), "A.".into()),
            (Kind::Heading, "Changed".into()),
            (Kind::Bullet(0), "B.".into()),
        ]
    );
}

#[test]
fn bold_code_and_links_become_styled_text() {
    let notes = parse("Use **Use V2** and `rpe`, see [the *guide*](https://x.test/a_(b)) ![logo](x.png) <https://y.test>");
    let block = &notes.blocks[0];
    assert_eq!(
        block.text(),
        "Use Use V2 and rpe, see the *guide* logo https://y.test"
    );
    let styled: Vec<_> = block
        .spans
        .iter()
        .filter(|s| s.bold || s.code)
        .map(|s| (s.text.as_str(), s.bold, s.code))
        .collect();
    assert_eq!(styled, [("Use V2", true, false), ("rpe", false, true)]);
}

#[test]
fn unmatched_markup_and_html_stay_as_text() {
    for text in [
        "2 ** 8 and a__b__c",
        "an open ` tick",
        "[not a link] (x)",
        "[open](never",
        "<script>alert(1)</script> <b>x</b>",
    ] {
        assert_eq!(parse(text).blocks[0].text(), text);
    }
}

#[test]
fn comments_and_direction_overrides_are_dropped() {
    assert_eq!(parse("a<!-- b -->c\u{202e}d\u{7}").blocks[0].text(), "acd");
    assert_eq!(parse("kept <!-- never closed\n- gone").blocks.len(), 1);
}

#[test]
fn wrapped_lines_join_and_nesting_is_clamped() {
    let notes = parse("- one\n  more\n            - deep\n\n> quoted\nnext");
    assert_eq!(
        lines(&notes),
        [
            (Kind::Bullet(0), "one more".into()),
            (Kind::Bullet(MAX_DEPTH), "deep".into()),
            (Kind::Paragraph, "quoted next".into()),
        ]
    );
}

#[test]
fn hostile_sizes_are_bounded_and_marked() {
    let many = "- item\n".repeat(MAX_BLOCKS + 50);
    let notes = parse(&many);
    assert_eq!(notes.blocks.len(), MAX_BLOCKS);
    assert!(notes.truncated);

    let long = "é".repeat(MAX_BYTES * 4);
    let notes = parse(&long);
    assert!(notes.truncated);
    assert_eq!(notes.blocks[0].text().chars().count(), MAX_BLOCK_CHARS + 1);

    for marker in ["[", "**", "`", "<", "<!--", "](("] {
        parse(&format!("x{}", marker.repeat(MAX_BYTES)));
    }
    assert!(!parse("short").truncated);
}
