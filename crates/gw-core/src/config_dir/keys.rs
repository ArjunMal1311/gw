//! Adding, listing and removing a service's keys.

use super::files::{read_optional, write_private};
use super::{ConfigDir, StoreError};
use crate::constants::MIN_ID_PREFIX_LENGTH;
use crate::credential::Credential;

impl ConfigDir {
    /// The keys stored for a service, in the order they were added.
    pub fn load_keys(&self, service: &str) -> Result<Vec<Credential>, StoreError> {
        self.require_service(service)?;
        let path = self.keys_path(service);
        let Some(yaml) = read_optional(&path)? else {
            return Ok(Vec::new());
        };
        let corrupt = |line| StoreError::CorruptKeys {
            path: path.clone(),
            line,
        };
        let keys: Vec<Credential> =
            serde_yaml_ng::from_str(&yaml).map_err(|e| corrupt(e.location().map(|l| l.line())))?;
        // A hand-edited file gets the same checks as `gw keys add`.
        for key in &keys {
            key.validate()?;
        }
        Ok(keys)
    }

    pub fn add_key(&self, service: &str, credential: Credential) -> Result<(), StoreError> {
        credential.validate()?;
        let mut keys = self.load_keys(service)?;
        if keys.iter().any(|k| k.api_key == credential.api_key) {
            return Err(StoreError::DuplicateKey(credential.suffix().to_string()));
        }
        keys.push(credential);
        self.write_keys(service, &keys)
    }

    /// Remove the one key matching `selector`: a full id, the start of an id (4+
    /// characters), or the key's last 4 characters.
    pub fn remove_key(&self, service: &str, selector: &str) -> Result<Credential, StoreError> {
        let mut keys = self.load_keys(service)?;
        let selector = selector.trim_start_matches('…');
        let matches: Vec<usize> = keys
            .iter()
            .enumerate()
            .filter(|(_, k)| {
                k.suffix() == selector
                    || (selector.len() >= MIN_ID_PREFIX_LENGTH && k.id().starts_with(selector))
            })
            .map(|(index, _)| index)
            .collect();
        match matches.as_slice() {
            [] => Err(StoreError::KeyNotFound),
            [index] => {
                let removed = keys.remove(*index);
                self.write_keys(service, &keys)?;
                Ok(removed)
            }
            several => Err(StoreError::AmbiguousKey(
                several.iter().map(|&i| keys[i].id()).collect(),
            )),
        }
    }

    fn write_keys(&self, service: &str, keys: &[Credential]) -> Result<(), StoreError> {
        self.init()?;
        let path = self.keys_path(service);
        let yaml = serde_yaml_ng::to_string(keys).map_err(|_| StoreError::CorruptKeys {
            path: path.clone(),
            line: None,
        })?;
        write_private(&path, &yaml)
    }
}
