use super::*;
use std::path::Path;

pub(super) fn files(store: &PanicRecoveryStore) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(store.logs_dir()) else {
        return Vec::new();
    };
    let mut names = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| valid(name))
        .collect::<Vec<_>>();
    names.sort_unstable_by(|a, b| b.cmp(a));
    names
}
fn valid(name: &str) -> bool {
    name.starts_with("panic-")
        && (name.ends_with(".dismissed") || name.ends_with(".sent"))
        && !name.contains(['/', '\\', ':'])
        && Path::new(name).file_name().is_some_and(|n| n == name)
}
pub(super) fn edit(store: &PanicRecoveryStore, name: &str, restore: bool) -> Result<(), String> {
    if !valid(name) {
        return Err("Invalid report name".into());
    }
    let path = store.logs_dir().join(name);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Report unavailable".into());
    }
    if restore {
        if !name.ends_with(".dismissed") {
            return Err("Cannot restore a sent report.".into());
        }
        let target = path.with_extension("json");
        if target.try_exists().unwrap_or(true) {
            return Err("A pending report already exists.".into());
        }
        std::fs::rename(path, target)
    } else {
        std::fs::remove_file(path)
    }
    .map_err(|e| e.to_string())
}
#[test]
fn archive_names_are_local() {
    assert!(valid("panic-x.dismissed"));
    assert!(!valid("panic-../a.sent"));
    assert!(!valid("panic-x.json"));
}

pub(super) fn read(store: &PanicRecoveryStore, name: String) -> Result<PanicLog, String> {
    if !valid(&name) {
        return Err("Invalid report name".into());
    }
    let path = store.logs_dir().join(&name);
    let limit = PanicRecoveryPolicy::default().max_single_log_bytes;
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= limit)
    {
        return Err("This report is unavailable or too large to review.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let capture = serde_json::from_slice::<rpe_intake::PanicCapture>(&bytes)
        .ok()
        .filter(|c| c.is_supported())
        .ok_or("Unsupported crash report format")?;
    Ok(PanicLog {
        file_name: name,
        capture: Some(capture),
        problem: None,
    })
}
