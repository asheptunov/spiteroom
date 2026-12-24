//! Windows takes the icon for File Explorer, the taskbar and the installed
//! shortcut from the app file. Without one, it shows a placeholder.
#![cfg(windows)]

fn contains(file: &[u8], part: &[u8]) -> bool {
    file.windows(part.len()).any(|w| w == part)
}

#[test]
fn the_app_file_contains_every_size_of_the_icon() {
    let app = std::fs::read(env!("CARGO_BIN_EXE_rpe-gui")).unwrap();
    let icon = include_bytes!("../../../assets/brand/spiteroom.ico");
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
