use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::*;
use crate::credential::{Credential, Secret};

const SERVICE: &str = "base_url: https://api.example.com\nauth: {type: bearer}\n";

/// A fresh folder with one service. Keep the `TempDir` alive: dropping it deletes
/// the folder.
fn setup() -> (TempDir, ConfigDir) {
    let temp = TempDir::new().unwrap();
    let dir = ConfigDir::new(temp.path().join("gw"));
    dir.save_service("demo", SERVICE, false).unwrap();
    (temp, dir)
}

fn key(value: &str) -> Credential {
    Credential::new(value, None, BTreeMap::new()).unwrap()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn folder_is_chosen_in_priority_order() {
    let resolve = |pairs: &[(&str, &str)]| {
        ConfigDir::resolve(|name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        })
        .map(|d| d.root().to_path_buf())
    };
    let all = [
        ("GW_CONFIG_DIR", "/a"),
        ("XDG_CONFIG_HOME", "/b"),
        ("HOME", "/c"),
    ];
    assert_eq!(resolve(&all).unwrap(), PathBuf::from("/a"));
    assert_eq!(resolve(&all[1..]).unwrap(), PathBuf::from("/b/gw"));
    assert_eq!(resolve(&all[2..]).unwrap(), PathBuf::from("/c/.config/gw"));
    assert!(matches!(resolve(&[]), Err(StoreError::NoHome)));
}

#[test]
fn keys_are_saved_owner_only() {
    let (_temp, dir) = setup();
    dir.add_key("demo", key("first-key-0001")).unwrap();
    assert_eq!(mode(&dir.keys_path("demo")), 0o600);
    assert_eq!(mode(&dir.root().join("keys")), 0o700);
}

#[test]
fn keys_round_trip_in_order() {
    let (_temp, dir) = setup();
    assert!(dir.load_keys("demo").unwrap().is_empty());
    let fields = BTreeMap::from([("account_id".into(), Secret::new("a1"))]);
    let first = Credential::new("first-key-0001", Some("work".into()), fields).unwrap();
    dir.add_key("demo", first.clone()).unwrap();
    dir.add_key("demo", key("second-key-0002")).unwrap();
    let loaded = dir.load_keys("demo").unwrap();
    assert_eq!(loaded, vec![first, key("second-key-0002")]);
}

#[test]
fn duplicate_keys_are_refused() {
    let (_temp, dir) = setup();
    dir.add_key("demo", key("first-key-0001")).unwrap();
    assert!(matches!(
        dir.add_key("demo", key("first-key-0001")),
        Err(StoreError::DuplicateKey(suffix)) if suffix == "0001"
    ));
}

#[test]
fn keys_need_an_existing_service() {
    let (_temp, dir) = setup();
    assert!(matches!(
        dir.add_key("nope", key("first-key-0001")),
        Err(StoreError::UnknownService(_))
    ));
    assert!(matches!(dir.load_keys("../demo"), Err(StoreError::Name(_))));
}

#[test]
fn remove_by_suffix_or_id() {
    let (_temp, dir) = setup();
    let (a, b) = (key("first-key-0001"), key("second-key-0002"));
    dir.add_key("demo", a.clone()).unwrap();
    dir.add_key("demo", b.clone()).unwrap();
    assert_eq!(dir.remove_key("demo", "…0001").unwrap(), a);
    assert_eq!(dir.remove_key("demo", &b.id()[..8]).unwrap(), b);
    assert!(matches!(
        dir.remove_key("demo", "0001"),
        Err(StoreError::KeyNotFound)
    ));
}

#[test]
fn ambiguous_removal_removes_nothing() {
    let (_temp, dir) = setup();
    dir.add_key("demo", key("alpha-key-9999")).unwrap();
    dir.add_key("demo", key("bravo-key-9999")).unwrap();
    assert!(matches!(
        dir.remove_key("demo", "9999"),
        Err(StoreError::AmbiguousKey(ids)) if ids.len() == 2
    ));
    assert_eq!(dir.load_keys("demo").unwrap().len(), 2);
}

#[test]
fn a_broken_keys_file_does_not_leak_its_contents() {
    let (_temp, dir) = setup();
    fs::write(
        dir.keys_path("demo"),
        "- api_key: secret-value-123\n  oops: 1\n",
    )
    .unwrap();
    let message = dir.load_keys("demo").unwrap_err().to_string();
    assert!(!message.contains("secret-value-123"), "{message}");
}

#[test]
fn services_are_listed_and_not_silently_replaced() {
    let (_temp, dir) = setup();
    dir.save_service("another", SERVICE, false).unwrap();
    assert_eq!(dir.list_services().unwrap(), ["another", "demo"]);
    assert!(matches!(
        dir.save_service("demo", SERVICE, false),
        Err(StoreError::ServiceExists(_))
    ));
    assert!(dir.save_service("demo", SERVICE, true).is_ok());
}

#[test]
fn an_invalid_service_is_not_written() {
    let (_temp, dir) = setup();
    assert!(
        dir.save_service("broken", "nonsense: true\n", false)
            .is_err()
    );
    assert!(!dir.service_path("broken").exists());
}
