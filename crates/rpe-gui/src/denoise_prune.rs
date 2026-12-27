//! Metadata and pruning never move a result when a checkbox changes.
use super::{catalog_dir, source_id, Usage, GIB};
use std::{collections::HashSet, fs, io, path::Path};

pub(super) fn refresh(root: &Path, catalog: &Path, limit: u64) -> io::Result<Usage> {
    fs::create_dir_all(root)?;
    let active = catalog_dir(root, catalog);
    if active.is_dir() {
        let refs = rpe_catalog::denoise_refs::enabled(catalog).map_err(io::Error::other)?;
        let pins: HashSet<_> = refs
            .into_iter()
            .map(|(p, f, detail)| format!("{}:{}", source_id(&p, f), u8::from(detail)))
            .collect();
        let mut temp = tempfile::NamedTempFile::new_in(&active)?;
        serde_json::to_writer(temp.as_file_mut(), &pins)?;
        temp.persist(active.join("enabled.json"))
            .map_err(|e| e.error)?;
    }
    trim(root, limit)
}

fn hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn trim(root: &Path, limit: u64) -> io::Result<Usage> {
    let mut usage = Usage::default();
    let mut unused = vec![];
    for dir in fs::read_dir(root)? {
        let dir = dir?;
        if !dir.file_type()?.is_dir() || !hash(&dir.file_name().to_string_lossy()) {
            continue;
        }
        // A missing or unreadable ownership snapshot must never cause a purge.
        let pins: Option<HashSet<String>> = fs::File::open(dir.path().join("enabled.json"))
            .ok()
            .and_then(|f| serde_json::from_reader(f).ok());
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some((source, key)) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".srnr"))
                .and_then(|s| s.split_once('-'))
            else {
                continue;
            };
            if !hash(source) || !matches!(key, "0" | "1" | "2" | "3") {
                continue;
            }
            let info = entry.metadata()?;
            // Older manifests protect both kinds until this catalog next opens.
            let detail = u8::from(matches!(key, "2" | "3"));
            if pins.as_ref().is_none_or(|set| {
                set.contains(source) || set.contains(&format!("{source}:{detail}"))
            }) {
                usage.protected += info.len();
            } else {
                usage.unused += info.len();
                unused.push((info.modified()?, entry.path(), info.len()));
            }
        }
    }
    unused.sort_unstable();
    for (_, path, size) in unused {
        if usage.unused <= limit {
            break;
        }
        fs::remove_file(path)?;
        usage.unused -= size;
    }
    usage.low = available(root)? < 2 * GIB;
    Ok(usage)
}

#[cfg(unix)]
pub(super) fn available(root: &Path) -> io::Result<u64> {
    let info = rustix::fs::statvfs(root)?;
    Ok(info.f_bavail.saturating_mul(info.f_frsize))
}
#[cfg(windows)]
pub(super) fn available(root: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let name: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: NUL-terminated path lives through the call and only the requested output is written.
    if unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}
