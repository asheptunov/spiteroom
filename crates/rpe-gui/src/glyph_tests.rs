//! Every symbol in the interface needs a glyph in the fonts egui bundles.
//! Without one it is drawn as an empty box (#272, #569). Classic UI uses only
//! those fonts, and Spiteroom 2.0 falls back to them.
use std::{collections::BTreeMap, path::Path};

/// Non-ASCII characters in the code of `source`, without comments and tests.
fn symbols(source: &str) -> Vec<char> {
    // An inline test module ends the code of a file. `mod name;` does not.
    let inline = |(at, _): &(usize, &str)| {
        let declared = source[*at..].lines().nth(1).unwrap_or_default();
        declared.starts_with("mod ") && declared.ends_with('{')
    };
    let tests = source.match_indices("#[cfg(test)]\n").find(inline);
    let code = &source[..tests.map_or(source.len(), |(at, _)| at)];
    let mut found = Vec::new();
    for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
        let line = line.split(" // ").next().unwrap();
        found.extend(line.chars().filter(|c| !c.is_ascii()));
        for escape in line.split("\\u{").skip(1) {
            let hex = escape.split('}').next().unwrap();
            let c = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
            found.extend(c.filter(|c| !c.is_ascii()));
        }
    }
    found
}

#[test]
fn every_symbol_in_the_interface_has_a_glyph() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut used: BTreeMap<char, String> = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name.starts_with("smoke_") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap().replace('\r', "");
        for c in symbols(&source) {
            used.entry(c).or_insert_with(|| name.clone());
        }
    }
    assert!(used.contains_key(&'…'), "the scan reads the sources");

    let ctx = egui::Context::default();
    let _ = ctx.run_ui(Default::default(), |_| {});
    let font = egui::FontId::proportional(14.);
    let missing: Vec<_> = used
        .iter()
        .filter(|(c, _)| !ctx.fonts_mut(|f| f.has_glyph(&font, **c)))
        .collect();
    assert!(missing.is_empty(), "drawn as empty boxes: {missing:?}");
}
