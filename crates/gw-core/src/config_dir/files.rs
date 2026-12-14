//! Low-level file helpers. `pub(super)` means "visible to the `config_dir` module only".

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::StoreError;
use crate::constants::PRIVATE_FILE_MODE;

/// Turn a raw I/O error into one that says which path failed.
pub(super) fn io_error(path: &Path) -> impl FnOnce(io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The file's text, or `None` if there is no such file.
pub(super) fn read_optional(path: &Path) -> Result<Option<String>, StoreError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(path)(e)),
    }
}

/// Replace a file safely: write a temporary file that is owner-only from the moment it
/// exists, then rename it over the target. A crash leaves either the old file or the new
/// one, never half of each.
pub(super) fn write_private(path: &Path, contents: &str) -> Result<(), StoreError> {
    let temp = path.with_extension("tmp");
    match fs::remove_file(&temp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_error(&temp)(e)),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE_MODE)
        .open(&temp)
        .map_err(io_error(&temp))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(io_error(&temp))?;
    fs::rename(&temp, path).map_err(io_error(path))
}
