//! Cargo-manifest reading: which directories are workspace members, and what
//! each member depends on. Nothing here looks at Rust source.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{anyhow, Context, Result};

pub(super) fn collect_deps(table: &toml::Table, out: &mut BTreeSet<String>) {
    // Dev-dependencies are excluded on purpose: they are test-only and never
    // reach a user, so they are not fan-out P6 cares about.
    for name in ["dependencies", "build-dependencies"] {
        if let Some(t) = table.get(name).and_then(|d| d.as_table()) {
            out.extend(t.keys().cloned());
        }
    }
}

pub(super) fn workspace_members(root: &Path) -> Result<Vec<String>> {
    let manifest = read_toml(&root.join("Cargo.toml"))?;
    let workspace = manifest
        .get("workspace")
        .ok_or_else(|| anyhow!("root Cargo.toml has no [workspace] table"))?;
    let members = workspace
        .get("members")
        .and_then(|m| m.as_array())
        .ok_or_else(|| anyhow!("root Cargo.toml has no [workspace] members"))?;
    let excluded: BTreeSet<String> = workspace
        .get("exclude")
        .and_then(|e| e.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(normalize)).collect())
        .unwrap_or_default();

    let mut out = BTreeSet::new();
    for pattern in members.iter().filter_map(|m| m.as_str()) {
        for member in expand_member(root, pattern) {
            if !excluded.contains(&member) {
                out.insert(member);
            }
        }
    }
    Ok(out.into_iter().collect())
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Expand one `[workspace] members` entry the way cargo does. A member may be
/// a glob (`crates/*`), in which case only directories that actually hold a
/// `Cargo.toml` become members. A literal path is returned as-is so a typo'd
/// member still fails loudly in `read_toml` rather than vanishing.
fn expand_member(root: &Path, pattern: &str) -> Vec<String> {
    let pattern = normalize(pattern);
    if !pattern.contains('*') {
        return vec![pattern];
    }

    let mut current = vec![String::new()];
    for segment in pattern.split('/').filter(|s| !s.is_empty()) {
        let mut next = Vec::new();
        for prefix in &current {
            if !segment.contains('*') {
                next.push(join_rel(prefix, segment));
                continue;
            }
            let dir = if prefix.is_empty() {
                root.to_path_buf()
            } else {
                root.join(prefix)
            };
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| glob_segment(segment, n))
                .collect();
            names.sort();
            next.extend(names.iter().map(|n| join_rel(prefix, n)));
        }
        current = next;
    }
    current.retain(|p| root.join(p).join("Cargo.toml").is_file());
    current
}

fn join_rel(prefix: &str, segment: &str) -> String {
    if prefix.is_empty() {
        segment.to_string()
    } else {
        format!("{prefix}/{segment}")
    }
}

/// Glob match within a single path segment: `*` matches any run of characters.
fn glob_segment(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // No `*` at all — the whole pattern was the literal prefix.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

pub(super) fn read_toml(path: &Path) -> Result<toml::Table> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    text.parse::<toml::Table>()
        .with_context(|| format!("parsing {}", path.display()))
}
