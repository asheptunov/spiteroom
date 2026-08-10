//! Syntactic measurement of one parsed `.rs` file: line counts, inline test
//! modules, `#[path]` test siblings, and the types/impls it declares.
//!
//! Everything here is purely syntactic — no name resolution, no type
//! inference, no macro expansion.

use std::collections::BTreeMap;

use syn::spanned::Spanned;

use super::TypeInfo;

#[derive(Default)]
pub(super) struct FileCounts {
    pub(super) inline_test_lines: usize,
    pub(super) largest_inline_test: usize,
    pub(super) path_siblings: Vec<String>,
}

/// Collects types and impls for one file, keyed by `(crate, type name)`.
pub(super) struct TypeCollector {
    krate: String,
    file: String,
    found: BTreeMap<(String, String), TypeInfo>,
}

impl TypeCollector {
    pub(super) fn new(krate: &str, file: &str) -> Self {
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

    pub(super) fn finish(self) -> BTreeMap<(String, String), TypeInfo> {
        self.found
    }
}

pub(super) fn walk_items(items: &[syn::Item], counts: &mut FileCounts, types: &mut TypeCollector) {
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
            && a.meta
                .require_list()
                .is_ok_and(|l| parse_cfg_preds(l.tokens.clone()).iter().any(implies_test))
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
pub(super) fn line_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.lines().count()
}
