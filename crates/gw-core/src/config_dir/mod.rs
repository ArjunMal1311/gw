//! The folder on disk that holds service definitions and keys:
//!
//! ```text
//! ~/.config/gw/
//!   services/<name>.yaml   what the service looks like (no secrets, safe to share)
//!   keys/<name>.yaml       the API keys: readable by the owner only (0600)
//! ```
//!
//! Location: `GW_CONFIG_DIR`, else `$XDG_CONFIG_HOME/gw`, else `$HOME/.config/gw`.
//!
//! This is configuration, not runtime state. Cooldowns and counters go to the store
//! (Redis or memory), identified by key id, never by the key itself.
//!
//! - `mod.rs`      where the folder is, and creating it
//! - `services.rs` saving and loading service files
//! - `keys.rs`     adding, listing and removing keys
//! - `files.rs`    low-level safe reading and writing
//! - `error.rs`    what can go wrong

mod error;
mod files;
mod keys;
mod services;

#[cfg(test)]
mod tests;

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub use error::StoreError;
use files::io_error;

use crate::constants::{
    APP_DIR_NAME, CONFIG_EXTENSION, ENV_CONFIG_DIR, ENV_HOME, ENV_XDG_CONFIG_HOME, KEYS_DIR,
    PRIVATE_DIR_MODE, SERVICES_DIR,
};

#[derive(Debug, Clone)]
pub struct ConfigDir {
    root: PathBuf,
}

impl ConfigDir {
    pub fn new(root: impl Into<PathBuf>) -> ConfigDir {
        ConfigDir { root: root.into() }
    }

    /// Pick the folder from environment-style variables (see the module docs).
    pub fn resolve(lookup: impl Fn(&str) -> Option<String>) -> Result<ConfigDir, StoreError> {
        let set = |name: &str| lookup(name).filter(|v| !v.is_empty());
        let root = if let Some(dir) = set(ENV_CONFIG_DIR) {
            PathBuf::from(dir)
        } else if let Some(dir) = set(ENV_XDG_CONFIG_HOME) {
            Path::new(&dir).join(APP_DIR_NAME)
        } else if let Some(home) = set(ENV_HOME) {
            Path::new(&home).join(".config").join(APP_DIR_NAME)
        } else {
            return Err(StoreError::NoHome);
        };
        Ok(ConfigDir::new(root))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn service_path(&self, name: &str) -> PathBuf {
        self.file_path(SERVICES_DIR, name)
    }

    pub fn keys_path(&self, name: &str) -> PathBuf {
        self.file_path(KEYS_DIR, name)
    }

    fn file_path(&self, folder: &str, name: &str) -> PathBuf {
        self.root
            .join(folder)
            .join(format!("{name}.{CONFIG_EXTENSION}"))
    }

    /// Create the folders if needed. Safe to run repeatedly.
    pub fn init(&self) -> Result<(), StoreError> {
        let services = self.root.join(SERVICES_DIR);
        let keys = self.root.join(KEYS_DIR);
        for dir in [&services, &keys] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(PRIVATE_DIR_MODE)
                .create(dir)
                .map_err(io_error(dir))?;
        }
        // Tighten the keys folder even if it already existed.
        fs::set_permissions(&keys, fs::Permissions::from_mode(PRIVATE_DIR_MODE))
            .map_err(io_error(&keys))
    }
}
