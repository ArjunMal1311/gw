use std::io::Write;

use tempfile::TempDir;

use super::*;

fn setup() -> (TempDir, ConfigDir) {
    let temp = TempDir::new().unwrap();
    let dir = ConfigDir::new(temp.path().join("gw"));
    run(|out| service_add(&dir, out, "gemini", None, None, false)).unwrap();
    (temp, dir)
}

/// Run a command and capture what it printed.
fn run(command: impl FnOnce(&mut dyn Write) -> CommandResult) -> Result<String, String> {
    let mut out = Vec::new();
    command(&mut out).map_err(|e| e.to_string())?;
    Ok(String::from_utf8(out).unwrap())
}

const A: &str = "AIzaFAKE-first-key-aaaa";
const B: &str = "AIzaFAKE-second-key-bbbb";

#[test]
fn adds_several_keys_and_never_prints_them() {
    let (_temp, dir) = setup();
    let input = format!("# my keys\n{A}\n\n{B}\n");
    let added = run(|out| keys_add(&dir, out, "gemini", &input, None, &[])).unwrap();
    let listed = run(|out| keys_list(&dir, out, None)).unwrap();
    for output in [&added, &listed] {
        assert!(!output.contains(A) && !output.contains(B), "{output}");
        assert!(
            output.contains("…aaaa") && output.contains("…bbbb"),
            "{output}"
        );
    }
    assert!(added.contains("2 added"));
}

#[test]
fn adding_a_stored_key_again_is_harmless() {
    let (_temp, dir) = setup();
    run(|out| keys_add(&dir, out, "gemini", A, None, &[])).unwrap();
    let again = run(|out| keys_add(&dir, out, "gemini", A, None, &[])).unwrap();
    assert!(again.contains("already stored") && again.contains("0 added"));
}

#[test]
fn one_bad_line_saves_nothing() {
    let (_temp, dir) = setup();
    let input = format!("{A}\nbad\n");
    let error = run(|out| keys_add(&dir, out, "gemini", &input, None, &[])).unwrap_err();
    assert!(error.contains("line 2"), "{error}");
    assert!(dir.load_keys("gemini").unwrap().is_empty());
}

#[test]
fn a_pasted_env_line_is_refused_without_echoing_it() {
    let (_temp, dir) = setup();
    let input = format!("GEMINI_API_KEY={A}");
    let error = run(|out| keys_add(&dir, out, "gemini", &input, None, &[])).unwrap_err();
    assert!(
        error.contains("NAME=value") && !error.contains(A),
        "{error}"
    );
}

#[test]
fn labels_and_fields_are_stored() {
    let (_temp, dir) = setup();
    let fields = ["account_id=acct1".to_string()];
    run(|out| keys_add(&dir, out, "gemini", A, Some("work".into()), &fields)).unwrap();
    let key = dir.load_keys("gemini").unwrap().remove(0);
    assert_eq!(key.label.as_deref(), Some("work"));
    assert_eq!(key.fields["account_id"].expose(), "acct1");
}

#[test]
fn remove_takes_the_last_four() {
    let (_temp, dir) = setup();
    run(|out| keys_add(&dir, out, "gemini", A, None, &[])).unwrap();
    run(|out| keys_remove(&dir, out, "gemini", "aaaa")).unwrap();
    assert!(dir.load_keys("gemini").unwrap().is_empty());
}

#[test]
fn unknown_template_names_the_available_ones() {
    let (_temp, dir) = setup();
    let error = run(|out| service_add(&dir, out, "nope", None, None, false)).unwrap_err();
    assert!(error.contains("elevenlabs"), "{error}");
}

#[test]
fn a_second_openai_compatible_service_can_be_added() {
    let (_temp, dir) = setup();
    let url = "https://api.groq.com/openai";
    run(|out| service_add(&dir, out, "openai", Some("groq"), Some(url), false)).unwrap();
    let listed = run(|out| service_list(&dir, out)).unwrap();
    assert!(listed.contains("groq") && listed.contains(url), "{listed}");
}
