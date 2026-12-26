use assert_cmd::Command;
use predicates::prelude::*;
#[test]
fn requested_ai_fails_clearly_and_only_switching_off_bypasses_the_model() {
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["canon.CR2"]) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("denoise.rpedb");
    let command = || {
        let mut cmd = Command::cargo_bin("rpe").unwrap();
        cmd.arg("--catalog")
            .arg(&catalog)
            .env("RPE_DENOISE_MODELS_DIR", dir.path().join("missing"));
        cmd
    };
    command().arg("import").arg(&paths[0]).assert().success();
    command()
        .args([
            "develop",
            "set",
            "1",
            "--ai-denoise",
            "true",
            "--ai-denoise-amount",
            "50",
        ])
        .assert()
        .success();
    command()
        .args(["render", "1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "AI denoise model is missing or invalid",
        ));
    command()
        .args(["develop", "set", "1", "--ai-denoise-amount", "0"])
        .assert()
        .success()
        .stdout(predicate::str::contains("enabled, amount 1"));
    command()
        .args(["develop", "set", "1", "--ai-denoise", "false"])
        .assert()
        .success();
    command()
        .args(["render", "1", "--max-dim", "96"])
        .assert()
        .success();
}
