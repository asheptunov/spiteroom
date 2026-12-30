//! Build-script helper that reads the repository-root `brand.toml` and exposes
//! every brand field to Rust crates as both `RPE_BRAND_*` compile-time env vars
//! (usable inside `concat!` and `const &str`) and a generated `$OUT_DIR/brand.rs`
//! module (providing typed constants and string-slice arrays).
//!
//! Zero external build-dependencies so adding brand access never increases any
//! crate's `crate_fan_out` budget.

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

enum Value {
    Str(String),
    List(Vec<String>),
}

const STRING_KEYS: &[(&str, &str)] = &[
    ("app.display_name", "DISPLAY_NAME"),
    ("app.slug", "SLUG"),
    ("app.executable_name", "EXECUTABLE_NAME"),
    ("app.bundle_name", "BUNDLE_NAME"),
    ("app.dmg_volume_name", "DMG_VOLUME_NAME"),
    ("app.macos_icon_stem", "MACOS_ICON_STEM"),
    ("app.windows_icon_file", "WINDOWS_ICON_FILE"),
    ("app.manufacturer", "MANUFACTURER"),
    ("app.dng_software", "DNG_SOFTWARE"),
    ("storage.app_dir", "APP_DIR"),
    ("storage.unix_app_dir", "UNIX_APP_DIR"),
    ("storage.managed_library_dir", "MANAGED_LIBRARY_DIR"),
    ("storage.home_dotdir", "HOME_DOTDIR"),
    ("storage.private_prefix", "PRIVATE_PREFIX"),
    ("storage.diagnostics_suffix", "DIAGNOSTICS_SUFFIX"),
    (
        "storage.diagnostics_default_name",
        "DIAGNOSTICS_DEFAULT_NAME",
    ),
    ("storage.windows_denoise_mutex", "WINDOWS_DENOISE_MUTEX"),
    (
        "storage.windows_denoise_test_mutex_prefix",
        "WINDOWS_DENOISE_TEST_MUTEX_PREFIX",
    ),
    ("storage.rtx_session_name", "RTX_SESSION_NAME"),
    ("platform.macos_bundle_id", "MACOS_BUNDLE_ID"),
    ("platform.windows_registry_key", "WINDOWS_REGISTRY_KEY"),
    ("platform.windows_upgrade_code", "WINDOWS_UPGRADE_CODE"),
    ("services.github_owner", "GITHUB_OWNER"),
    ("services.github_repo", "GITHUB_REPO"),
    ("services.intake_endpoint", "INTAKE_ENDPOINT"),
    ("services.intake_upload_header", "INTAKE_UPLOAD_HEADER"),
    (
        "services.intake_diagnostics_media_type",
        "INTAKE_DIAGNOSTICS_MEDIA_TYPE",
    ),
    ("services.update_user_agent", "UPDATE_USER_AGENT"),
    ("services.ai_fetch_user_agent", "AI_FETCH_USER_AGENT"),
    (
        "services.intake_user_agent_prefix",
        "INTAKE_USER_AGENT_PREFIX",
    ),
    ("services.mcp_server_name", "MCP_SERVER_NAME"),
];

const LIST_KEYS: &[(&str, &str)] = &[
    ("storage.legacy_app_dirs", "LEGACY_APP_DIRS"),
    ("storage.legacy_unix_app_dirs", "LEGACY_UNIX_APP_DIRS"),
];

/// Read `brand.toml`, emit `cargo:rustc-env=RPE_BRAND_*` variables, write
/// `$OUT_DIR/brand.rs`, and return the parsed string table for build scripts
/// that also embed metadata (such as Windows resource generation).
#[allow(dead_code)]
pub fn emit() -> BTreeMap<String, String> {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let brand_path = find_brand_toml(&manifest_dir);
    println!("cargo:rerun-if-changed={}", brand_path.display());
    println!("cargo:rerun-if-changed=../brand_build.rs");

    let text = fs::read_to_string(&brand_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", brand_path.display()));
    let parsed = parse_toml(&text);

    let mut strings = BTreeMap::new();
    let mut generated =
        String::from("// Auto-generated from brand.toml by crates/brand_build.rs.\n");

    for &(key, const_name) in STRING_KEYS {
        let Some(Value::Str(val)) = parsed.get(key) else {
            panic!("brand.toml missing string key `{key}`");
        };
        if val.contains('\n') || val.contains('\r') {
            panic!("brand.toml key `{key}` must be single-line");
        }
        println!("cargo:rustc-env=RPE_BRAND_{const_name}={val}");
        let _ = writeln!(
            generated,
            "#[allow(dead_code)]\npub const {const_name}: &str = {val:?};"
        );
        strings.insert(key.to_owned(), val.clone());
    }

    for &(key, const_name) in LIST_KEYS {
        let Some(Value::List(items)) = parsed.get(key) else {
            panic!("brand.toml missing string-list key `{key}`");
        };
        let _ = writeln!(
            generated,
            "#[allow(dead_code)]\npub const {const_name}: &[&str] = &{items:?};"
        );
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("brand.rs"), generated).expect("cannot write OUT_DIR/brand.rs");
    strings
}

fn find_brand_toml(start: &Path) -> PathBuf {
    for dir in start.ancestors() {
        let candidate = dir.join("brand.toml");
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("brand.toml not found above {}", start.display());
}

fn parse_toml(input: &str) -> BTreeMap<String, Value> {
    let mut section = String::new();
    let mut map = BTreeMap::new();
    for (idx, raw) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest
                .strip_suffix(']')
                .unwrap_or_else(|| panic!("brand.toml:{line_no}: unterminated section header"))
                .trim();
            section = name.to_owned();
            continue;
        }
        let (key, val_raw) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("brand.toml:{line_no}: expected `key = value`"));
        let key = key.trim();
        let full_key = if section.is_empty() {
            key.to_owned()
        } else {
            format!("{section}.{key}")
        };
        let val_str = val_raw.trim();
        let value = if val_str.starts_with('[') {
            Value::List(parse_string_list(val_str, line_no))
        } else {
            Value::Str(parse_quoted_string(val_str, line_no))
        };
        if map.insert(full_key.clone(), value).is_some() {
            panic!("brand.toml:{line_no}: duplicate key `{full_key}`");
        }
    }
    map
}

fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '#' {
            return &line[..i];
        }
    }
    line
}

fn parse_quoted_string(s: &str, line_no: usize) -> String {
    let inner = s
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or_else(|| panic!("brand.toml:{line_no}: expected double-quoted string, got {s}"));
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                other => panic!("brand.toml:{line_no}: unsupported escape \\{other:?}"),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_string_list(s: &str, line_no: usize) -> Vec<String> {
    let inner = s
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or_else(|| panic!("brand.toml:{line_no}: expected `[...]` list, got {s}"))
        .trim();
    if inner.is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut rest = inner;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if !rest.starts_with('"') {
            panic!("brand.toml:{line_no}: expected quoted list item near `{rest}`");
        }
        let mut end = 1;
        let bytes = rest.as_bytes();
        let mut escaped = false;
        while end < bytes.len() {
            if escaped {
                escaped = false;
            } else if bytes[end] == b'\\' {
                escaped = true;
            } else if bytes[end] == b'"' {
                break;
            }
            end += 1;
        }
        if end >= bytes.len() {
            panic!("brand.toml:{line_no}: unterminated string in list");
        }
        items.push(parse_quoted_string(&rest[..=end], line_no));
        rest = rest[end + 1..].trim_start();
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
        } else if !rest.is_empty() {
            panic!("brand.toml:{line_no}: expected `,` in list near `{rest}`");
        }
    }
    items
}
