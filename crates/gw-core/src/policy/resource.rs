//! Finding which resource (usually a model) a request is for.

use regex::Regex;
use serde_json::Value;

use crate::constants::MAX_RESOURCE_NAME_LENGTH;
use crate::service::{ResourceRule, compile_pattern};

pub enum ResourceFinder {
    None,
    Path(Regex),
    BodyJson(String),
}

impl ResourceFinder {
    pub fn new(rule: &ResourceRule) -> Result<ResourceFinder, regex::Error> {
        Ok(match rule {
            ResourceRule::None => ResourceFinder::None,
            ResourceRule::Path { regex } => ResourceFinder::Path(compile_pattern(regex)?),
            ResourceRule::BodyJson { pointer } => ResourceFinder::BodyJson(pointer.clone()),
        })
    }

    /// The resource name, or `None` if there is none or it looks odd. A request with
    /// no resource counts against the service's default limits.
    pub fn find(&self, path: &str, body: &[u8]) -> Option<String> {
        let found = match self {
            ResourceFinder::None => return None,
            ResourceFinder::Path(regex) => regex.captures(path)?.get(1)?.as_str().to_string(),
            ResourceFinder::BodyJson(pointer) => serde_json::from_slice::<Value>(body)
                .ok()?
                .pointer(pointer)?
                .as_str()?
                .to_string(),
        };
        is_safe_name(&found).then_some(found)
    }
}

/// Resource names end up in store keys, so only plain characters are accepted.
fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_RESOURCE_NAME_LENGTH
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '@'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_from_the_path() {
        let finder = ResourceFinder::new(&ResourceRule::Path {
            regex: "models/([^/:]+)".into(),
        })
        .unwrap();
        let path = "/v1beta/models/gemini-2.5-flash:generateContent";
        assert_eq!(finder.find(path, b""), Some("gemini-2.5-flash".into()));
        assert_eq!(finder.find("/v1beta/files", b""), None);
    }

    #[test]
    fn model_from_the_body() {
        let finder = ResourceFinder::new(&ResourceRule::BodyJson {
            pointer: "/model_id".into(),
        })
        .unwrap();
        assert_eq!(
            finder.find("/", br#"{"text":"hi","model_id":"eleven_v3"}"#),
            Some("eleven_v3".into())
        );
        assert_eq!(finder.find("/", b"not json"), None);
        assert_eq!(finder.find("/", br#"{"model_id": 5}"#), None);
    }

    #[test]
    fn odd_names_are_ignored() {
        let finder = ResourceFinder::new(&ResourceRule::BodyJson {
            pointer: "/model".into(),
        })
        .unwrap();
        assert_eq!(finder.find("/", br#"{"model":"a:b*"}"#), None);
        assert_eq!(finder.find("/", br#"{"model":""}"#), None);
        assert_eq!(
            finder.find("/", br#"{"model":"meta-llama/llama-3.3-70b"}"#),
            Some("meta-llama/llama-3.3-70b".into())
        );
    }
}
