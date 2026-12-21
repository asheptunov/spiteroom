//! Headless interaction coverage for the diagnostics preview and local export.

use std::collections::BTreeSet;

use egui_kittest::kittest::Queryable as _;
use rpe_diagnostics::{
    AppFacts, BundleInput, CatalogFacts, Fact, RedactionContext, RendererFacts, SanitizedSettings,
    SectionName, SystemFacts,
};

use super::*;

fn bundle_input() -> BundleInput {
    BundleInput {
        app: Fact::available(AppFacts {
            version: "0.2.0-test".to_owned(),
            build_sha: "abcdef0".to_owned(),
        }),
        system: Fact::available(SystemFacts {
            platform: "test-os".to_owned(),
            architecture: "test-arch".to_owned(),
        }),
        renderer: Fact::available(RendererFacts {
            renderer: "test-renderer".to_owned(),
            gpu: "test-gpu".to_owned(),
        }),
        catalog: Fact::available(CatalogFacts { schema_version: 7 }),
        settings: Fact::available(SanitizedSettings {
            auto_check_updates: true,
            update_channel: "Stable".to_owned(),
            clip_overlay_flash: false,
        }),
        recent_app_log: Fact::available(b"bounded test log\n".to_vec()),
        panic_backtrace: Fact::omitted("no panic log is available"),
        redaction: RedactionContext::default(),
    }
}

fn diagnostics_harness(app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.diagnostics_overlay_ui(ui.ctx()),
        app,
    );
    harness.set_size(egui::vec2(820.0, 740.0));
    harness.run();
    harness
}

#[test]
fn file_menu_opens_diagnostics_preview_and_cancel_closes_it() {
    let app = RpeApp::new(Catalog::open_in_memory().unwrap());
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.top_bar(ui);
            app.diagnostics_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 760.0));
    harness.run();

    harness.get_by_label("File").click();
    harness.run();
    harness.get_by_label("Export Diagnostic Bundle…").click();
    harness.run();
    assert!(harness.query_by_label("Diagnostic bundle").is_some());
    assert!(harness
        .query_by_label(
            "Choose which diagnostic details to save in a ZIP file. Expand a section to review the redacted data."
        )
        .is_some());

    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().support_flow.diagnostics_dialog.is_none());
}

#[test]
fn section_checkbox_controls_the_selected_bundle() {
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    app.open_diagnostics_with_input(bundle_input());
    let mut harness = diagnostics_harness(app);

    assert!(harness
        .state()
        .support_flow
        .diagnostics_dialog
        .as_ref()
        .unwrap()
        .included
        .contains(&SectionName::App));
    harness.get_by_label("Include app.json").click();
    harness.run();
    assert!(!harness
        .state()
        .support_flow
        .diagnostics_dialog
        .as_ref()
        .unwrap()
        .included
        .contains(&SectionName::App));
}

#[test]
fn injected_local_export_writes_exact_selected_deterministic_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let picked = dir.path().join("support");
    let expected_path = diagnostics::bundle_path(picked.clone());
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    app.open_diagnostics_with_input(bundle_input());
    app.support_flow.diagnostics_save_path = Some(picked);
    let mut harness = diagnostics_harness(app);

    harness.get_by_label("Include settings.json").click();
    harness.run();
    let expected_selection = harness
        .state()
        .support_flow
        .diagnostics_dialog
        .as_ref()
        .unwrap()
        .included
        .clone();
    let expected = rpe_diagnostics::BundleBuilder::default()
        .build_selected(&bundle_input(), &expected_selection)
        .unwrap();
    harness.get_by_label("Save locally…").click();
    harness.run();

    assert!(harness.state().support_flow.diagnostics_dialog.is_none());
    assert_eq!(std::fs::read(expected_path).unwrap(), expected);
    assert!(!expected_selection.contains(&SectionName::Settings));
}

#[test]
fn local_export_failure_keeps_preview_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-directory");
    std::fs::write(&blocker, b"file").unwrap();
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    app.open_diagnostics_with_input(bundle_input());
    app.support_flow.diagnostics_save_path = Some(blocker.join("support"));
    let mut harness = diagnostics_harness(app);

    harness.get_by_label("Save locally…").click();
    harness.run();
    let dialog = harness
        .state()
        .support_flow
        .diagnostics_dialog
        .as_ref()
        .unwrap();
    assert!(dialog
        .error
        .as_deref()
        .is_some_and(|error| error.starts_with("Could not save bundle:")));
    assert_eq!(dialog.included, bundle_input_selection());
}

fn bundle_input_selection() -> BTreeSet<SectionName> {
    rpe_diagnostics::BundleBuilder::default()
        .preview(&bundle_input())
        .unwrap()
        .included_sections()
}

#[test]
fn escape_dismisses_preview_without_saving() {
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    app.open_diagnostics_with_input(bundle_input());
    let mut h = diagnostics_harness(app);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().support_flow.diagnostics_dialog.is_none());
}

#[test]
fn diagnostic_preview_and_inclusion_are_independent() {
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    app.open_diagnostics_with_input(bundle_input());
    let mut h = diagnostics_harness(app);
    crate::v2::enable(&h.ctx, true);
    h.run_steps(10);
    let app_switch = h.get_by_label("Include app.json").rect();
    let other = h.get_by_label("Include settings.json").rect();
    assert!((app_switch.right() - other.right()).abs() <= 1.);
    let included = h
        .state()
        .support_flow
        .diagnostics_dialog
        .as_ref()
        .unwrap()
        .included
        .clone();
    h.get_by_label("app.json").click();
    h.run_steps(12);
    assert_eq!(
        h.state()
            .support_flow
            .diagnostics_dialog
            .as_ref()
            .unwrap()
            .included,
        included
    );
    assert!(h.query_by_label("Preview app.json").is_none());
}
