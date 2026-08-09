//! Parse the Cargo workspace into the facts the budgets are checked against.
//!
//! Everything here is syntactic. There is no name resolution, no type
//! inference, and no macro expansion — a budget check that needed those would
//! be a compiler, and this has to run in a second.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use syn::spanned::Spanned;

/// One `.rs` file under `crates/*/src`.
#[derive(Debug)]
pub struct RustFile {
    /// Repo-relative, forward slashes, so IDs are identical on every platform.
    pub path: String,
    pub krate: String,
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
                krate: name.clone(),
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

#[derive(Default)]
struct FileCounts {
    inline_test_lines: usize,
    largest_inline_test: usize,
    path_siblings: Vec<String>,
}

/// Collects types and impls for one file, keyed by `(crate, type name)`.
struct TypeCollector {
    krate: String,
    file: String,
    found: BTreeMap<(String, String), TypeInfo>,
}

impl TypeCollector {
    fn new(krate: &str, file: &str) -> Self {
        Self {
            krate: krate.to_string(),
            file: file.to_string(),
            found: BTreeMap::new(),
        }
    }

    fn slot(&mut self, name: &str) -> &mut TypeInfo {
        self.found
            .entry((self.krate.clone(), name.to_string()))
            .or_insert_with(|| TypeInfo {
                krate: self.krate.clone(),
                name: name.to_string(),
                def_file: self.file.clone(),
                ..TypeInfo::default()
            })
    }

    fn definition(&mut self, name: &str, fields: usize) {
        let file = self.file.clone();
        let slot = self.slot(name);
        slot.definitions += 1;
        slot.def_file = file;
        slot.fields = slot.fields.max(fields);
    }

    fn imp(&mut self, name: &str, methods: usize, lines: usize) {
        let slot = self.slot(name);
        slot.methods += methods;
        slot.impl_lines += lines;
    }

    fn finish(self) -> BTreeMap<(String, String), TypeInfo> {
        self.found
    }
}

fn walk_items(items: &[syn::Item], counts: &mut FileCounts, types: &mut TypeCollector) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                if is_cfg_test(&m.attrs) {
                    match &m.content {
                        Some((_, inner)) => {
                            // Inline test module: measured, then not descended
                            // into. Test code is not production surface.
                            let lines = span_lines(m.span());
                            counts.inline_test_lines += lines;
                            counts.largest_inline_test = counts.largest_inline_test.max(lines);
                            let _ = inner;
                        }
                        None => {
                            if let Some(p) = path_attr(&m.attrs) {
                                counts.path_siblings.push(p);
                            }
                        }
                    }
                } else if let Some((_, inner)) = &m.content {
                    walk_items(inner, counts, types);
                }
            }
            _ if is_cfg_test(item_attrs(item)) => {}
            syn::Item::Struct(s) => types.definition(&s.ident.to_string(), field_count(&s.fields)),
            syn::Item::Union(u) => types.definition(&u.ident.to_string(), u.fields.named.len()),
            syn::Item::Enum(e) => {
                // An enum's "fields" are its variants' payloads; the budget is
                // about how much loose state one value carries, so take the
                // widest variant rather than the variant count.
                let widest = e
                    .variants
                    .iter()
                    .map(|v| field_count(&v.fields))
                    .max()
                    .unwrap_or(0);
                types.definition(&e.ident.to_string(), widest);
            }
            syn::Item::Impl(i) => {
                if let Some(name) = self_type_name(&i.self_ty) {
                    let methods = i
                        .items
                        .iter()
                        .filter(|it| matches!(it, syn::ImplItem::Fn(_)))
                        .count();
                    types.imp(&name, methods, span_lines(i.span()));
                }
            }
            _ => {}
        }
    }
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::Union(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Fn(i) => &i.attrs,
        _ => &[],
    }
}

fn field_count(fields: &syn::Fields) -> usize {
    match fields {
        syn::Fields::Named(f) => f.named.len(),
        syn::Fields::Unnamed(f) => f.unnamed.len(),
        syn::Fields::Unit => 0,
    }
}

/// The bare type name an `impl` targets: `impl<T> Foo<T>` and
/// `impl Trait for Foo` both yield `Foo`. Anything that is not a plain path
/// (references, tuples, slices) yields `None` and is ignored — those are
/// foreign types, and the checker only reports types the workspace defines.
fn self_type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// A `cfg(…)` predicate, parsed only as far as one question needs: is this item
/// compiled *only* under `cfg(test)`? No feature set is resolved — that would
/// need a compiler — so anything not structurally test-gated is `Other`.
enum CfgPred {
    Test,
    Not,
    All(Vec<CfgPred>),
    Any(Vec<CfgPred>),
    /// `unix`, `feature = "test"`, a literal — anything with no bearing on
    /// whether the item is test-only.
    Other,
}

/// True when the predicate cannot hold unless `test` is enabled.
///
/// The two cases this exists to get right, both of which a substring match on
/// `"test"` / `"not"` gets wrong:
///
/// - `#[cfg(all(test, not(windows)))]` **is** test-only. Rejecting it because
///   the word `not` appears would count a test module as production lines.
/// - `#[cfg(feature = "test")]` is **not** test-only, and neither is
///   `#[cfg(any(test, unix))]` — both compile in a normal build, so treating
///   them as test code would hide production lines P4/P5 exist to surface.
fn implies_test(pred: &CfgPred) -> bool {
    match pred {
        CfgPred::Test => true,
        // `all(…)` holds only if every arm does, so one test arm is enough.
        CfgPred::All(inner) => inner.iter().any(implies_test),
        // `any(…)` holds if *some* arm does, so every arm must force test.
        CfgPred::Any(inner) => !inner.is_empty() && inner.iter().all(implies_test),
        // `not(test)` is the production-only fork; `not(windows)` says nothing
        // about test. Neither is ever test-only.
        CfgPred::Not | CfgPred::Other => false,
    }
}

fn parse_cfg_preds(tokens: proc_macro2::TokenStream) -> Vec<CfgPred> {
    use proc_macro2::{Delimiter, TokenTree};

    let mut out = Vec::new();
    let mut iter = tokens.into_iter().peekable();
    while let Some(tt) = iter.next() {
        let TokenTree::Ident(ident) = tt else {
            // Commas between predicates, and stray punctuation we do not model.
            continue;
        };
        let name = ident.to_string();
        match iter.peek() {
            // `all(…)` / `any(…)` / `not(…)`, or an unknown `foo(…)` form.
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                let inner = parse_cfg_preds(g.stream());
                iter.next();
                out.push(match name.as_str() {
                    "all" => CfgPred::All(inner),
                    "any" => CfgPred::Any(inner),
                    "not" => CfgPred::Not,
                    _ => CfgPred::Other,
                });
            }
            // `key = "value"` — never test-gating, and the value must be
            // consumed so a literal `"test"` is not mistaken for the bare ident.
            Some(TokenTree::Punct(p)) if p.as_char() == '=' => {
                iter.next();
                iter.next();
                out.push(CfgPred::Other);
            }
            _ if name == "test" => out.push(CfgPred::Test),
            _ => out.push(CfgPred::Other),
        }
    }
    out
}

/// True for `#[cfg(test)]` and compound forms that cannot hold outside a test
/// build, such as `#[cfg(all(test, unix))]`.
fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && a.meta.require_list().is_ok_and(|l| {
                parse_cfg_preds(l.tokens.clone())
                    .iter()
                    .any(implies_test)
            })
    })
}

fn path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|a| {
        if !a.path().is_ident("path") {
            return None;
        }
        match &a.meta.require_name_value().ok()?.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) => Some(s.value()),
            _ => None,
        }
    })
}

fn span_lines(span: proc_macro2::Span) -> usize {
    span.end().line.saturating_sub(span.start().line) + 1
}

/// Lines as a human counts them: a trailing newline does not open a new line.
fn line_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.lines().count()
}

fn collect_deps(table: &toml::Table, out: &mut BTreeSet<String>) {
    // Dev-dependencies are excluded on purpose: they are test-only and never
    // reach a user, so they are not fan-out P6 cares about.
    for name in ["dependencies", "build-dependencies"] {
        if let Some(t) = table.get(name).and_then(|d| d.as_table()) {
            out.extend(t.keys().cloned());
        }
    }
}

fn workspace_members(root: &Path) -> Result<Vec<String>> {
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

fn read_toml(path: &Path) -> Result<toml::Table> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    text.parse::<toml::Table>()
        .with_context(|| format!("parsing {}", path.display()))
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
