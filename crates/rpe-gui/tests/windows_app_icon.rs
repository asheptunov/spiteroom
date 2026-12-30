//! Windows takes the icon for File Explorer, the taskbar and the installed
//! shortcut from the app file. Without one, it shows a placeholder.
#![cfg(windows)]

fn contains(file: &[u8], part: &[u8]) -> bool {
    file.windows(part.len()).any(|w| w == part)
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0)) {
        out.extend(unit.to_le_bytes());
    }
    out
}

#[test]
fn the_app_file_contains_every_size_of_the_icon() {
    let app = std::fs::read(env!("CARGO_BIN_EXE_rpe-gui")).unwrap();
    let icon = include_bytes!(concat!(
        "../../../assets/brand/",
        env!("RPE_BRAND_WINDOWS_ICON_FILE")
    ));
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    assert!(count > 0);
    // Windows chooses a size from this list.
    let mut list = icon[..6].to_vec();
    for number in 1..=count {
        let entry = &icon[6 + 16 * (usize::from(number) - 1)..][..16];
        let field = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let image = &icon[field(12)..][..field(8)];
        assert!(
            contains(&app, image),
            "the image {number} of {count} is missing"
        );
        list.extend(&entry[..12]);
        list.extend(number.to_le_bytes());
    }
    assert!(contains(&app, &list), "the list of sizes is missing");
}

#[test]
fn the_app_file_contains_branded_version_info() {
    let app = std::fs::read(env!("CARGO_BIN_EXE_rpe-gui")).unwrap();
    let display_name = rpe_core::brand::DISPLAY_NAME;
    let exe_name = format!("{}.exe", rpe_core::brand::EXECUTABLE_NAME);
    for needle in [
        "VS_VERSION_INFO",
        "ProductName",
        "FileDescription",
        "OriginalFilename",
        display_name,
        exe_name.as_str(),
    ] {
        assert!(
            contains(&app, &utf16z(needle)),
            "version info is missing {needle:?}"
        );
    }
}
