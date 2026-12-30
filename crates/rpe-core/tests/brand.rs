//! Verifies that `brand.toml` is compiled cleanly into `rpe_core::brand`.

use rpe_core::brand;

#[test]
fn brand_manifest_values_are_populated_and_consistent() {
    assert!(!brand::DISPLAY_NAME.is_empty());
    assert!(!brand::SLUG.is_empty());
    assert!(!brand::EXECUTABLE_NAME.is_empty());
    assert!(
        !brand::EXECUTABLE_NAME.eq_ignore_ascii_case("rpe-gui"),
        "packaged executable name must not be the internal rpe-gui target name"
    );
    assert!(brand::BUNDLE_NAME.ends_with(".app"));
    assert_eq!(rpe_core::raw::DNG_SOFTWARE, brand::DNG_SOFTWARE);
    assert!(!brand::LEGACY_APP_DIRS.is_empty());
    assert!(!brand::LEGACY_UNIX_APP_DIRS.is_empty());
    assert!(brand::INTAKE_ENDPOINT.starts_with("https://"));
}
