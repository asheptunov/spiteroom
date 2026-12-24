//! Part of the build script. File Explorer, the taskbar and the installed
//! shortcut take their icon from the app file, so the Windows build has to
//! contain it. The `.ico` images go into a compiled resource file unchanged,
//! so building does not need a resource compiler.
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

const ICON: &str = "../../assets/brand/spiteroom.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

pub fn link() {
    println!("cargo:rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let compiled = out.join("app_icon.res");
    let icon = fs::read(ICON).unwrap_or_else(|e| panic!("Cannot read {ICON}: {e}"));
    fs::write(&compiled, resources(&icon)).expect("Cannot write the icon resource");
    let linked = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        to_object(&compiled)
    } else {
        compiled
    };
    println!("cargo:rustc-link-arg-bins={}", linked.display());
}

/// GNU linkers take a resource only as an object file.
fn to_object(compiled: &Path) -> PathBuf {
    println!("cargo:rerun-if-env-changed=WINDRES");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let object = compiled.with_extension("o");
    let status = Command::new(&windres)
        .args(["-J", "res", "-O", "coff", "-i"])
        .arg(compiled)
        .arg("-o")
        .arg(&object)
        .status()
        .unwrap_or_else(|e| panic!("Cannot run {windres:?} for the app icon: {e}"));
    assert!(
        status.success(),
        "{windres:?} failed on the app icon ({status})"
    );
    object
}

/// Each image becomes a resource of its own. A group lists them with the same
/// fields as the `.ico` directory, but with a number instead of a file offset.
fn resources(icon: &[u8]) -> Vec<u8> {
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    let mut group = icon[..6].to_vec();
    // An empty resource marks the 32-bit file format.
    let mut file = resource(0, 0, &[]);
    for number in 1..=count {
        let entry = &icon[6 + 16 * (usize::from(number) - 1)..][..16];
        let field = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (size, offset) = (field(8), field(12));
        file.extend(resource(RT_ICON, number, &icon[offset..offset + size]));
        group.extend(&entry[..12]);
        group.extend(number.to_le_bytes());
    }
    file.extend(resource(RT_GROUP_ICON, 1, &group));
    file
}

fn resource(kind: u16, number: u16, data: &[u8]) -> Vec<u8> {
    const HEADER: u32 = 32;
    const US_ENGLISH: u32 = 0x0409;
    let mut out = Vec::with_capacity(data.len() + 36);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(HEADER.to_le_bytes());
    for id in [kind, number] {
        out.extend(0xffff_u16.to_le_bytes());
        out.extend(id.to_le_bytes());
    }
    // Data version, memory flags and language, version, characteristics.
    let language = if kind == 0 { 0 } else { US_ENGLISH << 16 };
    for word in [0, language, 0, 0] {
        out.extend(word.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}
