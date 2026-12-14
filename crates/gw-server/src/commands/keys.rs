//! `gw keys add | list | remove`. Messages never repeat a key.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::Write;

use gw_core::config_dir::{ConfigDir, StoreError};
use gw_core::credential::{Credential, Secret};

use super::CommandResult;
use crate::constants::NO_SERVICES_HINT;

/// Add keys from `input`: one per line, blank lines and `#` comments ignored.
/// Every line is checked before anything is saved.
pub fn keys_add(
    dir: &ConfigDir,
    out: &mut dyn Write,
    service: &str,
    input: &str,
    label: Option<String>,
    fields: &[String],
) -> CommandResult {
    dir.load_service(service)?; // fail early on an unknown service
    let fields = parse_fields(fields)?;
    let credentials = parse_keys(input, label.as_deref(), &fields)?;

    let mut added = 0;
    for credential in credentials {
        let shown = format!("…{} (id {})", credential.suffix(), credential.id());
        match dir.add_key(service, credential) {
            Ok(()) => {
                added += 1;
                writeln!(out, "added {shown}")?;
            }
            Err(StoreError::DuplicateKey(_)) => writeln!(out, "already stored {shown}")?,
            Err(other) => return Err(other.into()),
        }
    }
    let total = dir.load_keys(service)?.len();
    writeln!(out, "{added} added; `{service}` now has {total} key(s)")?;
    Ok(())
}

pub fn keys_list(dir: &ConfigDir, out: &mut dyn Write, service: Option<&str>) -> CommandResult {
    let names = match service {
        Some(name) => vec![name.to_string()],
        None => dir.list_services()?,
    };
    if names.is_empty() {
        writeln!(out, "{NO_SERVICES_HINT}")?;
    }
    for name in names {
        let keys = dir.load_keys(&name)?;
        writeln!(out, "{name} ({} key(s))", keys.len())?;
        for key in keys {
            writeln!(
                out,
                "  {}  …{}  {}",
                key.id(),
                key.suffix(),
                key.label.as_deref().unwrap_or("")
            )?;
        }
    }
    Ok(())
}

pub fn keys_remove(
    dir: &ConfigDir,
    out: &mut dyn Write,
    service: &str,
    selector: &str,
) -> CommandResult {
    let removed = dir.remove_key(service, selector)?;
    writeln!(
        out,
        "removed …{} (id {}) from `{service}`",
        removed.suffix(),
        removed.id()
    )?;
    Ok(())
}

/// Turn the typed or piped text into credentials.
fn parse_keys(
    input: &str,
    label: Option<&str>,
    fields: &BTreeMap<String, Secret>,
) -> Result<Vec<Credential>, Box<dyn Error>> {
    let mut credentials = Vec::new();
    for (index, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let number = index + 1;
        if looks_like_assignment(line) {
            return Err(
                format!("line {number} looks like NAME=value; pass only the key itself").into(),
            );
        }
        let credential = Credential::new(line, label.map(String::from), fields.clone())
            .map_err(|e| format!("line {number}: {e}"))?;
        credentials.push(credential);
    }
    if credentials.is_empty() {
        return Err("no key given".into());
    }
    if label.is_some() && credentials.len() > 1 {
        return Err("--label names one key; add several keys without it".into());
    }
    Ok(credentials)
}

/// Turn `["account_id=abc"]` into a map.
fn parse_fields(fields: &[String]) -> Result<BTreeMap<String, Secret>, Box<dyn Error>> {
    fields
        .iter()
        .map(|field| match field.split_once('=') {
            Some((name, value)) if !name.is_empty() && !value.is_empty() => {
                Ok((name.to_string(), Secret::new(value)))
            }
            // The argument is not echoed: it may hold a secret.
            _ => Err("--field must look like name=value".into()),
        })
        .collect()
}

/// Catches a pasted `.env` line such as `GEMINI_API_KEY=abc`.
fn looks_like_assignment(line: &str) -> bool {
    line.trim_start_matches("export ")
        .split_once('=')
        .is_some_and(|(name, value)| {
            !value.is_empty()
                && !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        })
}
