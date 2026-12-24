//! Content-addressed binding for standalone creative XMP looks (#587).
//! A saved look ID is a SHA-256 digest, never a filesystem path, UUID, or display name.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use super::CreativeLook;

/// SHA-256 of the complete standalone XMP look file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LookId([u8; 32]);

impl LookId {
    pub fn from_sha256(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for LookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for LookId {
    type Err = &'static str;
    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        const INVALID: &str = "expected a 64-character lowercase creative look ID";
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(INVALID);
        }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| INVALID)?;
        }
        Ok(Self(bytes))
    }
}

impl TryFrom<String> for LookId {
    type Error = &'static str;
    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<LookId> for String {
    fn from(value: LookId) -> Self {
        value.to_string()
    }
}

/// Verified, immutable creative look snapshot supplied by the outer storage layer.
#[derive(Debug)]
pub struct ResolvedLook {
    id: LookId,
    look: CreativeLook,
}

impl ResolvedLook {
    pub fn new(id: LookId, look: CreativeLook) -> Self {
        Self { id, look }
    }

    pub fn id(&self) -> LookId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.look.name
    }

    pub fn look(&self) -> &CreativeLook {
        &self.look
    }
}
