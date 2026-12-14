//! Everything that can go wrong with the config folder. No message ever contains a key.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::credential::CredentialError;
use crate::service::ServiceError;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("cannot find a config folder: set GW_CONFIG_DIR or HOME")]
    NoHome,
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Name(ServiceError),
    #[error("service `{name}`: {source}")]
    Service { name: String, source: ServiceError },
    #[error("unknown service `{0}` (see `gw service list`)")]
    UnknownService(String),
    #[error("service `{0}` already exists (use --force to replace its definition)")]
    ServiceExists(String),
    // Deliberately only a position: the parser's own message can quote file contents.
    #[error("{} is not a valid keys file{}", path.display(), at_line(*line))]
    CorruptKeys { path: PathBuf, line: Option<usize> },
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error("that key is already stored for this service (ends in …{0})")]
    DuplicateKey(String),
    // The selector is not echoed: someone may have typed a whole key.
    #[error("no key matches (give a key id, or the last 4 characters)")]
    KeyNotFound,
    #[error("more than one key matches; use one of these ids: {}", .0.join(", "))]
    AmbiguousKey(Vec<String>),
}

fn at_line(line: Option<usize>) -> String {
    line.map(|l| format!(" (problem near line {l})"))
        .unwrap_or_default()
}
