//! Part of the build script. File Explorer, the taskbar, Task Manager, and the
//! installed shortcut take their icon and display metadata from the Windows PE
//! resources in the app file. Both the `.ico` images and `VS_VERSION_INFO` are
//! written directly into a compiled `.res` file so building needs no external
//! resource compiler.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

pub fn link(brand: &BTreeMap<String, String>) {
    let icon_file = brand
        .get("app.windows_icon_file")
        .expect("brand.toml missing app.windows_icon_file");
    let icon_path = format!("../../assets/brand/{icon_file}");
    println!("cargo:rerun-if-changed={icon_path}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let display_name = brand
        .get("app.display_name")
        .expect("brand.toml missing app.display_name");
    let manufacturer = brand
        .get("app.manufacturer")
        .expect("brand.toml missing app.manufacturer");
    let executable_name = brand
        .get("app.executable_name")
        .expect("brand.toml missing app.executable_name");
    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let compiled = out.join("app_icon.res");
    let icon = fs::read(&icon_path).unwrap_or_else(|e| panic!("Cannot read {icon_path}: {e}"));
    let mut res = resources(&icon);
    let ver = version_info(display_name, manufacturer, executable_name, &version);
    res.extend(resource(RT_VERSION, 1, &ver));
    fs::write(&compiled, res).expect("Cannot write the icon resource");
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

/// Build a standard Win32 `VS_VERSION_INFO` block so Task Manager, File
/// Explorer, and Properties show the branded product name rather than the
/// internal Cargo binary name.
fn version_info(
    display_name: &str,
    manufacturer: &str,
    executable_name: &str,
    version: &str,
) -> Vec<u8> {
    let (major, minor, patch) = parse_semver(version);
    let version_ms = (u32::from(major) << 16) | u32::from(minor);
    let version_ls = u32::from(patch) << 16;
    let version_quad = format!("{major}.{minor}.{patch}.0");
    let exe_file = format!("{executable_name}.exe");

    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BD_u32, // dwSignature
        0x0001_0000,     // dwStrucVersion
        version_ms,      // dwFileVersionMS
        version_ls,      // dwFileVersionLS
        version_ms,      // dwProductVersionMS
        version_ls,      // dwProductVersionLS
        0x0000_003F,     // dwFileFlagsMask
        0x0000_0000,     // dwFileFlags
        0x0004_0004,     // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001,     // dwFileType (VFT_APP)
        0x0000_0000,     // dwFileSubtype
        0x0000_0000,     // dwFileDateMS
        0x0000_0000,     // dwFileDateLS
    ] {
        fixed.extend(word.to_le_bytes());
    }

    let entries = [
        ("CompanyName", manufacturer),
        ("FileDescription", display_name),
        ("FileVersion", version_quad.as_str()),
        ("InternalName", executable_name),
        ("OriginalFilename", exe_file.as_str()),
        ("ProductName", display_name),
        ("ProductVersion", version),
    ];
    let string_nodes: Vec<Vec<u8>> = entries
        .into_iter()
        .map(|(k, v)| version_string_block(k, v))
        .collect();
    let string_table = version_block("040904B0", 1, 0, &[], &string_nodes);
    let string_file_info = version_block("StringFileInfo", 1, 0, &[], &[string_table]);

    let mut translation = Vec::with_capacity(4);
    translation.extend(0x0409_u16.to_le_bytes()); // US English
    translation.extend(0x04B0_u16.to_le_bytes()); // Unicode code page (1200)
    let var_node = version_block("Translation", 0, 4, &translation, &[]);
    let var_file_info = version_block("VarFileInfo", 1, 0, &[], &[var_node]);

    version_block(
        "VS_VERSION_INFO",
        0,
        fixed.len() as u16,
        &fixed,
        &[string_file_info, var_file_info],
    )
}

fn version_string_block(key: &str, value: &str) -> Vec<u8> {
    let utf16 = utf16z(value);
    let word_len = (utf16.len() / 2) as u16;
    version_block(key, 1, word_len, &utf16, &[])
}

fn version_block(
    key: &str,
    kind: u16,
    value_len: u16,
    value: &[u8],
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(0_u16.to_le_bytes()); // patched to wLength below
    out.extend(value_len.to_le_bytes());
    out.extend(kind.to_le_bytes());
    out.extend(utf16z(key));
    align4(&mut out);
    out.extend(value);
    if !children.is_empty() {
        align4(&mut out);
        for (idx, child) in children.iter().enumerate() {
            out.extend(child);
            if idx + 1 < children.len() {
                align4(&mut out);
            }
        }
    }
    let len = u16::try_from(out.len()).expect("VS_VERSION_INFO block exceeds u16");
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0)) {
        out.extend(unit.to_le_bytes());
    }
    out
}

fn align4(buf: &mut Vec<u8>) {
    buf.resize(buf.len().next_multiple_of(4), 0);
}

fn parse_semver(version: &str) -> (u16, u16, u16) {
    let core = version.split('-').next().unwrap_or(version);
    let mut parts = core.split('.');
    let major = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor, patch)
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
