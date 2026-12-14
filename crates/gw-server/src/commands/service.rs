//! `gw service templates | add | list`

use std::io::Write;

use gw_core::config_dir::ConfigDir;

use super::CommandResult;
use crate::constants::NO_SERVICES_HINT;
use crate::templates::{self, TEMPLATES};

pub fn service_templates(out: &mut dyn Write) -> CommandResult {
    for template in TEMPLATES {
        writeln!(out, "{:<12} {}", template.name, template.description)?;
    }
    Ok(())
}

pub fn service_add(
    dir: &ConfigDir,
    out: &mut dyn Write,
    template: &str,
    name: Option<&str>,
    base_url: Option<&str>,
    force: bool,
) -> CommandResult {
    let Some(found) = templates::find(template) else {
        let known: Vec<&str> = TEMPLATES.iter().map(|t| t.name).collect();
        return Err(format!(
            "unknown template `{template}`; available: {}",
            known.join(", ")
        )
        .into());
    };
    let name = name.unwrap_or(found.name);
    let yaml = match base_url {
        Some(url) => templates::with_base_url(found.yaml, url),
        None => found.yaml.to_string(),
    };
    let config = dir.save_service(name, &yaml, force)?;
    writeln!(out, "added service `{name}` -> {}", config.base_url)?;
    writeln!(out, "settings: {}", dir.service_path(name).display())?;
    writeln!(out, "next: gw keys add {name}")?;
    Ok(())
}

pub fn service_list(dir: &ConfigDir, out: &mut dyn Write) -> CommandResult {
    let names = dir.list_services()?;
    if names.is_empty() {
        writeln!(out, "{NO_SERVICES_HINT}")?;
        return Ok(());
    }
    // One broken file should not hide the others, so problems are shown per line.
    for name in names {
        match (dir.load_service(&name), dir.load_keys(&name)) {
            (Ok(config), Ok(keys)) => {
                writeln!(out, "{name:<14} {} key(s)  {}", keys.len(), config.base_url)?
            }
            (Err(e), _) | (_, Err(e)) => writeln!(out, "{name:<14} INVALID: {e}")?,
        }
    }
    Ok(())
}
