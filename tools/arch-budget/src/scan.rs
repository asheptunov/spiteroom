//! Parse the Cargo workspace into the facts the budgets are checked against.
//!
//! Everything here is syntactic. There is no name resolution, no type
//! inference, and no macro expansion — a budget check that needed those would
//! be a compiler, and this has to run in a second.
//!
//! This file owns the facts and the crate-at-a-time walk. Reading Cargo
//! manifests lives in `scan_manifest`; measuring one parsed file lives in
//! `scan_syntax`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};

#[path = "scan_manifest.rs"]
mod manifest;
#[path = "scan_syntax.rs"]
mod syntax;

use manifest::{collect_deps, read_toml, workspace_members};
use syntax::{line_count, walk_items, FileCounts, TypeCollector};

/// One `.rs` file under `crates/*/src`.
#[derive(Debug)]
pub struct RustFile {
    /// Repo-relative, forward slashes, so IDs are identical on every platform.
    /// The crate is not stored: the path already begins with `crates/<name>/`,
    /// and a second copy is a second thing to keep in sync.
    pub path: String,
    pub total_lines: usize,
    /// Lines inside inline `#[cfg(test)] mod … { … }` blocks.
    pub inline_test_lines: usize,
    /// The largest single inline test module, for P4.
    pub largest_inline_test: usize,
    /// True when some `#[cfg(test)] #[path = "…"] mod …;` points at this file.
    pub is_test_sibling: bool,
}

impl RustFile {
    pub fn production_lines(&self) -> usize {
        self.total_lines.saturating_sub(self.inline_test_lines)
    }
}

/// A type defined in the workspace, with every `impl` block that targets it.
#[derive(Debug, Default)]
pub struct TypeInfo {
    pub krate: String,
    pub name: String,
    pub def_file: String,
    /// How many times this name is defined in this crate. >1 means the
    /// syntactic key is ambiguous and the type is skipped (see `checks`).
    pub definitions: usize,
    pub fields: usize,
    pub methods: usize,
    pub impl_lines: usize,
}

#[derive(Debug)]
pub struct CrateInfo {
    pub name: String,
    pub has_lib: bool,
    pub has_bin: bool,
    /// Line count of `src/main.rs`, when the crate has one.
    pub main_rs: Option<(String, usize)>,
    /// Direct dependencies, normal + build. Dev-dependencies are excluded:
    /// they are test-only and never reach a user.
    pub deps: BTreeSet<String>,
}

#[derive(Debug)]
pub struct Workspace {
    pub crates: Vec<CrateInfo>,
    pub files: Vec<RustFile>,
    pub types: Vec<TypeInfo>,
}

pub fn scan(root: &Path) -> Result<Workspace> {
    let members = workspace_members(root)?;
    let mut crates = Vec::new();
    let mut files = Vec::new();
    let mut types: BTreeMap<(String, String), TypeInfo> = BTreeMap::new();

    for member in members {
        let dir = root.join(&member);
        let manifest = read_toml(&dir.join("Cargo.toml"))?;
        let name = manifest
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .ok_or_else(|| anyhow!("{member}/Cargo.toml has no package.name"))?
            .to_string();

        let src = dir.join("src");
        let has_lib = manifest.get("lib").is_some() || src.join("lib.rs").is_file();
        let has_bin = manifest.get("bin").is_some()
            || src.join("main.rs").is_file()
            || dir.join("src/bin").is_dir();

        let mut deps = BTreeSet::new();
        collect_deps(&manifest, &mut deps);
        // Platform-gated deps count too. They are real edges in the dependency
        // graph on the platform that selects them — `rpe-gui` declares `rfd`
        // this way — and leaving them out would let any crate duck P6 by
        // moving a dependency under `[target.'cfg(…)'.dependencies]`.
        if let Some(targets) = manifest.get("target").and_then(|t| t.as_table()) {
            for spec in targets.values().filter_map(|t| t.as_table()) {
                collect_deps(spec, &mut deps);
            }
        }

        // Pass 1: parse every file, collect its counts and any `#[path]` test
        // siblings it declares. Sibling marking needs the whole crate first,
        // because the declaring file and the sibling are different files.
        let mut siblings: BTreeSet<String> = BTreeSet::new();
        let mut crate_files = Vec::new();
        for path in rust_files(&src)? {
            let rel = relative(root, &path);
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            let parsed =
                syn::parse_file(&text).with_context(|| format!("parsing {}", path.display()))?;

            let mut counts = FileCounts::default();
            let mut collector = TypeCollector::new(&name, &rel);
            walk_items(&parsed.items, &mut counts, &mut collector);

            for decl in &counts.path_siblings {
                if let Some(parent) = path.parent() {
                    siblings.insert(relative(root, &parent.join(decl)));
                }
            }
            for (key, info) in collector.finish() {
                let entry = types.entry(key).or_default();
                merge_type(entry, info);
            }

            crate_files.push(RustFile {
                path: rel,
                total_lines: line_count(&text),
                inline_test_lines: counts.inline_test_lines,
                largest_inline_test: counts.largest_inline_test,
                is_test_sibling: false,
            });
        }

        // Pass 2: a file is a test sibling only if something actually
        // `#[path]`-includes it under `#[cfg(test)]`. Naming a production file
        // `foo_tests.rs` therefore does not buy it the larger budget.
        for file in &mut crate_files {
            file.is_test_sibling = siblings.contains(&file.path);
        }
        let main_rs = crate_files
            .iter()
            .find(|f| f.path.ends_with("/src/main.rs"))
            .map(|f| (f.path.clone(), f.total_lines));
        files.extend(crate_files);

        crates.push(CrateInfo {
            name,
            has_lib,
            has_bin,
            main_rs,
            deps,
        });
    }

    Ok(Workspace {
        crates,
        files,
        types: types.into_values().collect(),
    })
}

fn merge_type(entry: &mut TypeInfo, other: TypeInfo) {
    if entry.name.is_empty() {
        entry.krate = other.krate;
        entry.name = other.name;
    }
    if other.definitions > 0 {
        // A later definition must not overwrite the first file we saw it in;
        // `definitions > 1` is what makes the checker skip the type anyway.
        if entry.definitions == 0 {
            entry.def_file = other.def_file;
            entry.fields = other.fields;
        }
        entry.definitions += other.definitions;
    }
    entry.methods += other.methods;
    entry.impl_lines += other.impl_lines;
}

fn rust_files(src: &Path) -> Result<Vec<PathBuf>> {
    if !src.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(src).sort_by_file_name() {
        let entry = entry?;
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|e| e == "rs") {
            out.push(entry.into_path());
        }
    }
    Ok(out)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
