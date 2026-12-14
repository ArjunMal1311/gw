//! Saving and loading service files.

use std::fs;
use std::io;

use super::files::{io_error, read_optional, write_private};
use super::{ConfigDir, StoreError};
use crate::constants::{CONFIG_EXTENSION, SERVICES_DIR};
use crate::service::{ServiceConfig, validate_service_name};

// A second `impl` block for `ConfigDir`: Rust lets one type's methods span files.
impl ConfigDir {
    /// Validate `yaml` and save it as service `name`. Nothing is written if it is invalid.
    pub fn save_service(
        &self,
        name: &str,
        yaml: &str,
        overwrite: bool,
    ) -> Result<ServiceConfig, StoreError> {
        validate_service_name(name).map_err(StoreError::Name)?;
        let config = parse(name, yaml)?;
        self.init()?;
        let path = self.service_path(name);
        if path.exists() && !overwrite {
            return Err(StoreError::ServiceExists(name.to_string()));
        }
        write_private(&path, yaml)?;
        Ok(config)
    }

    pub fn load_service(&self, name: &str) -> Result<ServiceConfig, StoreError> {
        // Validating first also stops a name like `../x` from escaping the folder.
        validate_service_name(name).map_err(StoreError::Name)?;
        let path = self.service_path(name);
        let yaml =
            read_optional(&path)?.ok_or_else(|| StoreError::UnknownService(name.to_string()))?;
        parse(name, &yaml)
    }

    /// Names of all defined services, sorted. A missing folder means none yet.
    pub fn list_services(&self) -> Result<Vec<String>, StoreError> {
        let dir = self.root.join(SERVICES_DIR);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(&dir)(e)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry.map_err(io_error(&dir))?.path();
            if path.extension().is_some_and(|ext| ext == CONFIG_EXTENSION)
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && validate_service_name(stem).is_ok()
            {
                names.push(stem.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    pub(super) fn require_service(&self, name: &str) -> Result<(), StoreError> {
        validate_service_name(name).map_err(StoreError::Name)?;
        if self.service_path(name).is_file() {
            Ok(())
        } else {
            Err(StoreError::UnknownService(name.to_string()))
        }
    }
}

fn parse(name: &str, yaml: &str) -> Result<ServiceConfig, StoreError> {
    ServiceConfig::parse(yaml).map_err(|source| StoreError::Service {
        name: name.to_string(),
        source,
    })
}
