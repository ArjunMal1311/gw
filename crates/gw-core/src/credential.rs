//! One API key (plus any extra fields a service needs, such as an account id).
//!
//! The aim of this module is to make leaking a key hard to do by accident:
//! the secret lives in a `Secret` whose `Debug` output is redacted, so printing or
//! logging a `Credential` can never reveal it. Reading it takes an explicit `.expose()`,
//! which is easy to search for in code review.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::constants::{KEY_ID_BYTES, KEY_SUFFIX_LENGTH, MIN_KEY_LENGTH};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CredentialError {
    // None of these messages include the rejected value.
    #[error("key is too short (need at least {MIN_KEY_LENGTH} characters)")]
    TooShort,
    #[error("key contains spaces, line breaks or non-ASCII characters")]
    BadCharacters,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)] // in YAML it is just a string
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    /// The real value. Only call this where the key is actually sent or saved.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

// Written by hand instead of derived: the derived version would print the key.
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(redacted)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub api_key: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Anything else the service needs. Treated as secret too.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Secret>,
}

impl Credential {
    pub fn new(
        api_key: &str,
        label: Option<String>,
        fields: BTreeMap<String, Secret>,
    ) -> Result<Credential, CredentialError> {
        let credential = Credential {
            api_key: Secret::new(api_key.trim()),
            label,
            fields,
        };
        credential.validate()?;
        Ok(credential)
    }

    pub fn validate(&self) -> Result<(), CredentialError> {
        let key = self.api_key.expose();
        if !key.chars().all(|c| c.is_ascii_graphic()) {
            return Err(CredentialError::BadCharacters);
        }
        if key.len() < MIN_KEY_LENGTH {
            return Err(CredentialError::TooShort);
        }
        Ok(())
    }

    /// Stable identifier used everywhere instead of the key itself (including, later,
    /// in Redis): the first 16 hex characters of its SHA-256. Same scheme as the Python
    /// service.
    pub fn id(&self) -> String {
        Sha256::digest(self.api_key.expose().as_bytes())
            .iter()
            .take(KEY_ID_BYTES)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The last 4 characters, the most of a key that is ever shown.
    pub fn suffix(&self) -> &str {
        let key = self.api_key.expose();
        // Safe to slice by bytes: `validate` guarantees ASCII.
        &key[key.len().saturating_sub(KEY_SUFFIX_LENGTH)..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-test-ABCDEFGH1234";

    fn credential(key: &str) -> Result<Credential, CredentialError> {
        Credential::new(key, None, BTreeMap::new())
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        let c = credential(&format!("  {KEY}\n")).unwrap();
        assert_eq!(c.api_key.expose(), KEY);
    }

    #[test]
    fn unusable_keys_are_refused() {
        assert_eq!(credential("short"), Err(CredentialError::TooShort));
        assert_eq!(
            credential("two words here"),
            Err(CredentialError::BadCharacters)
        );
        assert_eq!(
            credential("ключ-ключ-ключ"),
            Err(CredentialError::BadCharacters)
        );
    }

    #[test]
    fn id_is_a_stable_hash_not_the_key() {
        let c = credential(KEY).unwrap();
        // sha256("abcdefgh") starts with 9c56cc51b374c3ba
        assert_eq!(credential("abcdefgh").unwrap().id(), "9c56cc51b374c3ba");
        assert_eq!(c.id(), credential(KEY).unwrap().id());
        assert_eq!(c.id().len(), 16);
        assert!(!c.id().contains("ABCD"));
    }

    #[test]
    fn suffix_is_the_last_four() {
        assert_eq!(credential(KEY).unwrap().suffix(), "1234");
    }

    #[test]
    fn debug_output_never_contains_secrets() {
        let fields = BTreeMap::from([("account_id".to_string(), Secret::new("acct-SECRET"))]);
        let c = Credential::new(KEY, Some("work".into()), fields).unwrap();
        let printed = format!("{c:?}");
        assert!(!printed.contains(KEY), "{printed}");
        assert!(!printed.contains("acct-SECRET"), "{printed}");
        assert!(printed.contains("work"));
    }
}
