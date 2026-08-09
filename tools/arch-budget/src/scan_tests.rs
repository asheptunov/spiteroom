use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// A throwaway workspace on disk. No environment or cwd mutation — `scan`
/// takes its root as an argument precisely so tests never need either.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arch-budget-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn minimal() -> Fixture {
    let f = Fixture::new();
    f.write("Cargo.toml", "[workspace]\nmembers = [\"crates/app\"]\n");
    f.write(
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\nserde = \"1\"\n",
    );
    f
}

fn file<'a>(ws: &'a Workspace, name: &str) -> &'a RustFile {
    ws.files
        .iter()
        .find(|f| f.path.ends_with(name))
        .unwrap_or_else(|| panic!("no file ending in {name}; have {:?}", ws.files))
}

fn ty<'a>(ws: &'a Workspace, name: &str) -> &'a TypeInfo {
    ws.types.iter().find(|t| t.name == name).unwrap()
}

#[test]
fn counts_fields_and_methods_across_impl_blocks() {
    let f = minimal();
    f.write(
        "crates/app/src/lib.rs",
        r#"
pub struct App { a: u8, b: u8, c: u8 }

impl App {
    fn one(&self) {}
    fn two(&self) {}
}

impl Default for App {
    fn default() -> Self { Self { a: 0, b: 0, c: 0 } }
}
"#,
    );
    let ws = scan(f.root()).unwrap();
    let app = ty(&ws, "App");
    assert_eq!(app.fields, 3);
    // Trait impls count: behavior hanging off the type is behavior, and
    // excluding them would let a god object hide inside `impl App for …`.
    assert_eq!(app.methods, 3);
    assert_eq!(app.definitions, 1);
}

#[test]
fn inline_test_module_is_measured_and_excluded_from_production_lines() {
    let f = minimal();
    f.write(
        "crates/app/src/lib.rs",
        "pub fn keep() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n",
    );
    let ws = scan(f.root()).unwrap();
    let lib = file(&ws, "lib.rs");
    assert_eq!(lib.total_lines, 7);
    // Lines 3-7: the `#[cfg(test)]` attribute counts as part of the module.
    // That line exists only because the test module does, so charging it to
    // production would let every inline module understate itself by one.
    assert_eq!(lib.inline_test_lines, 5);
    assert_eq!(lib.largest_inline_test, 5);
    assert_eq!(lib.production_lines(), 2);
}

#[test]
fn types_inside_a_test_module_do_not_count() {
    let f = minimal();
    f.write(
        "crates/app/src/lib.rs",
        "#[cfg(test)]\nmod tests {\n    struct Helper { a: u8 }\n    impl Helper { fn go(&self) {} }\n}\n",
    );
    let ws = scan(f.root()).unwrap();
    assert!(
        ws.types.iter().all(|t| t.name != "Helper"),
        "{:?}",
        ws.types
    );
}

#[test]
fn cfg_not_test_is_production_code() {
    let f = minimal();
    f.write(
        "crates/app/src/lib.rs",
        "#[cfg(not(test))]\nmod real {\n    pub struct Live { a: u8 }\n}\n",
    );
    let ws = scan(f.root()).unwrap();
    let lib = file(&ws, "lib.rs");
    assert_eq!(lib.inline_test_lines, 0);
    assert_eq!(ty(&ws, "Live").fields, 1);
}

#[test]
fn only_a_path_included_module_is_a_test_sibling() {
    let f = minimal();
    f.write("crates/app/src/lib.rs", "mod thing;\nmod decoy_tests;\n");
    f.write(
        "crates/app/src/thing.rs",
        "pub struct Thing;\n\n#[cfg(test)]\n#[path = \"thing_tests.rs\"]\nmod tests;\n",
    );
    f.write("crates/app/src/thing_tests.rs", "#[test]\nfn t() {}\n");
    // Named like a sibling, but nothing #[path]-includes it. It must not
    // inherit the larger sibling budget.
    f.write("crates/app/src/decoy_tests.rs", "pub fn real_code() {}\n");

    let ws = scan(f.root()).unwrap();
    assert!(file(&ws, "thing_tests.rs").is_test_sibling);
    assert!(!file(&ws, "decoy_tests.rs").is_test_sibling);
}

#[test]
fn crate_shape_and_direct_deps() {
    let f = minimal();
    f.write("crates/app/src/main.rs", "fn main() {}\n");
    let ws = scan(f.root()).unwrap();
    let app = &ws.crates[0];
    assert!(app.has_bin);
    assert!(!app.has_lib);
    assert_eq!(app.main_rs.as_ref().unwrap().1, 1);
    assert!(app.deps.contains("serde"));
}

#[test]
fn compound_cfg_predicates_are_classified_structurally_not_by_substring() {
    let f = minimal();
    f.write(
        "crates/app/src/lib.rs",
        concat!(
            // Test-only despite containing the word `not`.
            "#[cfg(all(test, not(windows)))]\nmod a {\n    struct Ta { x: u8 }\n}\n",
            // Production: a feature that happens to be named "test".
            "#[cfg(feature = \"test\")]\nmod b {\n    pub struct Pb { x: u8 }\n}\n",
            // Production: compiles in a normal build whenever `unix` holds.
            "#[cfg(any(test, unix))]\nmod c {\n    pub struct Pc { x: u8 }\n}\n",
        ),
    );
    let ws = scan(f.root()).unwrap();
    let names: Vec<&str> = ws.types.iter().map(|t| t.name.as_str()).collect();
    assert!(!names.contains(&"Ta"), "{names:?}");
    assert!(names.contains(&"Pb"), "{names:?}");
    assert!(names.contains(&"Pc"), "{names:?}");
    // Only module `a` is test code: 4 lines.
    assert_eq!(file(&ws, "lib.rs").inline_test_lines, 4);
}

#[test]
fn platform_gated_dependencies_count_toward_fan_out() {
    let f = minimal();
    f.write(
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\nserde = \"1\"\n\n\
         [target.'cfg(windows)'.dependencies]\nrfd = \"0.14\"\n",
    );
    f.write("crates/app/src/lib.rs", "pub fn keep() {}\n");
    let ws = scan(f.root()).unwrap();
    let deps = &ws.crates.iter().find(|c| c.name == "app").unwrap().deps;
    assert!(deps.contains("rfd"), "{deps:?}");
    assert!(deps.contains("serde"), "{deps:?}");
}

#[test]
fn a_globbed_member_list_expands_and_honors_exclude() {
    let f = Fixture::new();
    f.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/skipme\"]\n",
    );
    for name in ["one", "two", "skipme"] {
        f.write(
            &format!("crates/{name}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\n"),
        );
        f.write(&format!("crates/{name}/src/lib.rs"), "pub fn k() {}\n");
    }
    // A directory with no manifest is not a member, and must not error.
    f.write("crates/notacrate/README.md", "hi\n");

    let ws = scan(f.root()).unwrap();
    let mut names: Vec<&str> = ws.crates.iter().map(|c| c.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["one", "two"]);
}
