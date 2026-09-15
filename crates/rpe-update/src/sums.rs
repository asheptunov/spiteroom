//! Parsing for the `SHA256SUMS` release asset.
//!
//! `.github/workflows/release.yml`'s `publish` job generates this with
//! `shasum -a 256 --text`, which is the same `<64 lowercase hex><two
//! spaces><filename>` format `sha256sum`/`shasum -a 256` (text mode) always
//! produce. The manually-cut `v0.1.0` release carries a file in this exact
//! shape, so the parser targets it verbatim rather than a looser format.

use std::collections::HashMap;

use crate::error::{Result, UpdateError};

/// A parsed `SHA256SUMS` file: filename -> lowercase hex digest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sums(HashMap<String, String>);

impl Sums {
    /// Parses a `SHA256SUMS` file body.
    ///
    /// Each non-blank line must be `<64 hex chars><two spaces><filename>`.
    /// Returns [`UpdateError::Malformed`] if any non-blank line doesn't match,
    /// so a corrupted or truncated checksums file fails loudly at parse time
    /// rather than silently missing an entry a download later needs.
    pub fn parse(body: &str) -> Result<Self> {
        let mut entries = HashMap::new();
        for line in body.lines() {
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            let (digest, name) = line.split_once("  ").ok_or_else(|| {
                UpdateError::Malformed(format!("SHA256SUMS line is not `<hex>  <name>`: {line:?}"))
            })?;
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(UpdateError::Malformed(format!(
                    "SHA256SUMS line has an invalid SHA-256 digest: {line:?}"
                )));
            }
            if name.is_empty() {
                return Err(UpdateError::Malformed(format!(
                    "SHA256SUMS line has an empty filename: {line:?}"
                )));
            }
            entries.insert(name.to_string(), digest.to_ascii_lowercase());
        }
        Ok(Self(entries))
    }

    /// Looks up the expected lowercase hex digest for `filename`.
    ///
    /// Returns [`UpdateError::Malformed`] rather than `Option::None` so
    /// callers get one error type to propagate for every "can't verify this
    /// download" case (missing entry or unparsable file alike).
    pub fn expected_digest(&self, filename: &str) -> Result<&str> {
        self.0
            .get(filename)
            .map(String::as_str)
            .ok_or_else(|| UpdateError::Malformed(format!("no SHA256SUMS entry for {filename:?}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verbatim from the published v0.1.0 SHA256SUMS: these are the names that
    // release actually shipped, kept as-is through the Spiteroom rename so the
    // parser stays proven against a real historical file.
    const REAL_V0_1_0: &str = "\
b56712c1da72de372c544b051701c7ac52ecfb1b0dd17dfbe52879fb173a612a  RawPhotoEditor-0.1.0-x64.msi
cb7342542273a87069fa08bd3354ac4d4b9823bb15bc4ae4835bf30052f9cf32  RawPhotoEditor-0.1.0-universal.dmg
";

    #[test]
    fn parses_real_release_format() {
        let sums = Sums::parse(REAL_V0_1_0).unwrap();
        assert_eq!(
            sums.expected_digest("RawPhotoEditor-0.1.0-x64.msi")
                .unwrap(),
            "b56712c1da72de372c544b051701c7ac52ecfb1b0dd17dfbe52879fb173a612a"
        );
        assert_eq!(
            sums.expected_digest("RawPhotoEditor-0.1.0-universal.dmg")
                .unwrap(),
            "cb7342542273a87069fa08bd3354ac4d4b9823bb15bc4ae4835bf30052f9cf32"
        );
    }

    #[test]
    fn missing_entry_is_malformed() {
        let sums = Sums::parse(REAL_V0_1_0).unwrap();
        let err = sums.expected_digest("nonexistent.msi").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn ignores_blank_lines() {
        let body = format!("\n{REAL_V0_1_0}\n\n");
        let sums = Sums::parse(&body).unwrap();
        assert_eq!(
            sums.expected_digest("RawPhotoEditor-0.1.0-x64.msi")
                .unwrap(),
            "b56712c1da72de372c544b051701c7ac52ecfb1b0dd17dfbe52879fb173a612a"
        );
    }

    #[test]
    fn rejects_line_without_two_space_separator() {
        let err = Sums::parse("deadbeef RawPhotoEditor-0.1.0-x64.msi").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_short_digest() {
        let err = Sums::parse("deadbeef  RawPhotoEditor-0.1.0-x64.msi").unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_non_hex_digest() {
        let bad_digest = "z".repeat(64);
        let err = Sums::parse(&format!("{bad_digest}  file.msi")).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn rejects_empty_filename() {
        let digest = "a".repeat(64);
        let err = Sums::parse(&format!("{digest}  ")).unwrap_err();
        assert!(matches!(err, UpdateError::Malformed(_)));
    }

    #[test]
    fn digest_lookup_is_case_insensitive_on_input() {
        let digest_upper = "B".repeat(64);
        let sums = Sums::parse(&format!("{digest_upper}  file.msi")).unwrap();
        assert_eq!(
            sums.expected_digest("file.msi").unwrap(),
            "b".repeat(64).as_str()
        );
    }

    #[test]
    fn empty_body_parses_to_no_entries() {
        let sums = Sums::parse("").unwrap();
        assert!(sums.expected_digest("anything").is_err());
    }
}
