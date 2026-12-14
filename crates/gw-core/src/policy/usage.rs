//! Reading how much a call used (tokens, characters…). Recorded, not enforced.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::service::UsageRule;

/// True if any rule reads the response body (so the body has to be kept to look at).
pub fn needs_body(rules: &[UsageRule]) -> bool {
    rules.iter().any(|r| r.body_pointer.is_some())
}

/// One number per unit that could be found. `header` looks up a response header.
pub fn read_usage(
    rules: &[UsageRule],
    header: impl Fn(&str) -> Option<String>,
    body: Option<&Value>,
) -> BTreeMap<String, f64> {
    let mut usage = BTreeMap::new();
    for rule in rules {
        let value = match &rule.body_pointer {
            Some(pointer) => body.and_then(|b| b.pointer(pointer)).and_then(as_number),
            None => rule
                .headers
                .iter()
                .find_map(|name| header(name))
                .and_then(|text| text.trim().parse::<f64>().ok()),
        };
        if let Some(value) = value.filter(|v| v.is_finite()) {
            usage.insert(rule.unit.clone(), value);
        }
    }
    usage
}

fn as_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(unit: &str, pointer: Option<&str>, headers: &[&str]) -> UsageRule {
        UsageRule {
            unit: unit.into(),
            body_pointer: pointer.map(String::from),
            headers: headers.iter().map(|h| h.to_string()).collect(),
        }
    }

    #[test]
    fn reads_body_and_headers() {
        let rules = [
            rule("input_tokens", Some("/usage/in"), &[]),
            rule("output_tokens", Some("/usage/out"), &[]),
            rule("characters", None, &["character-cost", "x-character-count"]),
        ];
        let body = json!({"usage": {"in": 12, "out": "30"}});
        let usage = read_usage(
            &rules,
            |name| (name == "x-character-count").then(|| "250".to_string()),
            Some(&body),
        );
        assert_eq!(usage["input_tokens"], 12.0);
        assert_eq!(usage["output_tokens"], 30.0);
        assert_eq!(usage["characters"], 250.0);
        assert!(needs_body(&rules));
        assert!(!needs_body(&rules[2..]));
    }

    #[test]
    fn missing_values_are_left_out() {
        let rules = [rule("input_tokens", Some("/usage/in"), &[])];
        assert!(read_usage(&rules, |_| None, None).is_empty());
        assert!(read_usage(&rules, |_| None, Some(&json!({}))).is_empty());
    }
}
