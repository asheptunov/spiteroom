use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use rpe_intake::{canonical_request_sha256, ApiError, Receipt, Submission, ValidationCode};
use serde::Deserialize;
use serde_json::Value;

fn contract_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("contract")
}

fn fixture_root() -> PathBuf {
    contract_root().join("fixtures/v1")
}

fn validation_now() -> DateTime<Utc> {
    "2026-01-02T03:04:05Z".parse().unwrap()
}

#[derive(Deserialize)]
struct FixtureManifest {
    schema_version: String,
    fixtures: Vec<FixtureCase>,
}

#[derive(Deserialize)]
struct FixtureCase {
    file: String,
    schema: String,
    expect: String,
}

#[test]
fn every_exact_intake_fixture_has_the_expected_compatibility_result() {
    let manifest: FixtureManifest =
        serde_json::from_slice(&fs::read(fixture_root().join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest.schema_version, "1");
    assert_eq!(manifest.fixtures.len(), 46);

    for fixture in manifest.fixtures {
        let bytes = fs::read(fixture_root().join(&fixture.file)).unwrap();
        let valid = match fixture.schema.as_str() {
            "submission" => Submission::from_json(&bytes, validation_now()).is_ok(),
            "receipt" => Receipt::from_json(&bytes).is_ok(),
            "error" => ApiError::from_json(&bytes).is_ok(),
            other => panic!("unexpected fixture schema {other}"),
        };
        assert_eq!(valid, fixture.expect == "valid", "{}", fixture.file);
    }
}

#[test]
fn imported_schema_files_match_the_source_compatibility_snapshot() {
    let snapshot: Value = serde_json::from_slice(
        &fs::read(contract_root().join("contracts/compatibility/v1.snapshot.json")).unwrap(),
    )
    .unwrap();
    let digests = snapshot["canonical_file_sha256"].as_object().unwrap();
    assert_eq!(digests.len(), 17);
    for (relative, expected) in digests {
        let bytes = fs::read(contract_root().join(relative)).unwrap();
        assert_eq!(
            canonical_request_sha256(&bytes).unwrap(),
            expected.as_str().unwrap(),
            "{relative} differs from immutable contract provenance"
        );
    }
}

#[test]
fn serialization_preserves_v1_shape_without_null_optional_fields() {
    let bytes =
        fs::read(fixture_root().join("valid/v1-feature_request-minimal-valid.json")).unwrap();
    let submission = Submission::from_json(&bytes, validation_now()).unwrap();
    let serialized = submission.to_json_bytes(validation_now()).unwrap();
    let value: Value = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(value, serde_json::from_slice::<Value>(&bytes).unwrap());
    assert!(!serialized.windows(4).any(|window| window == b"null"));
}

#[test]
fn schema_version_is_an_exact_string_dispatch_key() {
    let path = fixture_root().join("valid/v1-feature_request-minimal-valid.json");
    let mut value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    for version in [
        Value::from(1),
        Value::from("01"),
        Value::from("2"),
        Value::Null,
    ] {
        value["schema_version"] = version;
        let bytes = serde_json::to_vec(&value).unwrap();
        let error = Submission::from_json(&bytes, validation_now()).unwrap_err();
        assert_eq!(error.code, ValidationCode::UnsupportedSchemaVersion);
    }
}

#[test]
fn submitted_at_accepts_exactly_twenty_four_hours_but_not_one_microsecond_more() {
    let path = fixture_root().join("valid/v1-feature_request-minimal-valid.json");
    let mut value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let now = validation_now();
    value["submitted_at"] = Value::String(
        (now + Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
    );
    assert!(Submission::from_json(&serde_json::to_vec(&value).unwrap(), now).is_ok());
    value["submitted_at"] = Value::String(
        (now + Duration::hours(24) + Duration::microseconds(1))
            .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
    );
    let error = Submission::from_json(&serde_json::to_vec(&value).unwrap(), now).unwrap_err();
    assert_eq!(error.code, ValidationCode::SubmittedAtTooFarFuture);
}

#[test]
fn canonical_digest_normalizes_only_line_endings() {
    let path = fixture_root().join("valid/v1-feature_request-minimal-valid.json");
    let mut crlf: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    crlf["payload"]["description"] = Value::String("first\r\nsecond\rthird".into());
    let mut lf = crlf.clone();
    lf["payload"]["description"] = Value::String("first\nsecond\nthird".into());
    assert_eq!(
        canonical_request_sha256(&serde_json::to_vec(&crlf).unwrap()).unwrap(),
        canonical_request_sha256(&serde_json::to_vec(&lf).unwrap()).unwrap()
    );
    assert_eq!(crlf["payload"]["description"], "first\r\nsecond\rthird");
}
