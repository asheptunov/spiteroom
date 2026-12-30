//! Golden CLI transcripts (`tests/cmd/*.trycmd`): a readable, runnable record
//! of the `rpe` command surface — top-level and per-subcommand `--help`,
//! `--version`, and the clap error paths. These are the owner-facing E2E
//! regression surface: a diff here is a visible, reviewable change to the CLI
//! contract.
//!
//! Only catalog-free, fixture-free commands live here, so they run anywhere and
//! stay deterministic. Behavioral flows that need a real catalog or a decoded
//! RAW stay in `cli.rs` (assert_cmd, fixture-gated).
//!
//! Intentionally changed the CLI? Regenerate the expected output:
//!   `TRYCMD=overwrite cargo test -p rpe-cli --test cli_trycmd`
//! then review the diff.

#[test]
fn cli_transcripts() {
    trycmd::TestCases::new()
        .register_bin("rpe", trycmd::cargo::cargo_bin("rpe"))
        .case("tests/cmd/*.trycmd");
}

#[test]
fn cli_help_uses_brand_display_name() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rpe"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(rpe_core::brand::DISPLAY_NAME),
        "expected CLI help to contain brand display name, got:\n{stdout}"
    );
}
