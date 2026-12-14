//! Built-in service templates. They live in gw-server, not gw-core, because the core
//! must not know any vendor. A template is only a starting YAML file: `gw service add`
//! copies it into the config folder, where you can edit it freely.

pub struct Template {
    pub name: &'static str,
    pub description: &'static str,
    pub yaml: &'static str,
}

// `include_str!` reads the file at COMPILE time and puts its text into the binary, so
// the installed `gw` needs no template files next to it.
pub const TEMPLATES: &[Template] = &[
    Template {
        name: "gemini",
        description: "Google Gemini (AI Studio keys)",
        yaml: include_str!("../templates/gemini.yaml"),
    },
    Template {
        name: "elevenlabs",
        description: "ElevenLabs",
        yaml: include_str!("../templates/elevenlabs.yaml"),
    },
    Template {
        name: "openai",
        description: "OpenAI and compatible APIs (use --name and --base-url for others)",
        yaml: include_str!("../templates/openai.yaml"),
    },
    Template {
        name: "apify",
        description: "Apify (one key per account; pin follow-up calls with x-gw-key-id)",
        yaml: include_str!("../templates/apify.yaml"),
    },
];

pub fn find(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.name == name)
}

/// The template text with its `base_url:` line replaced. Editing the text, rather than
/// parsing and re-writing the YAML, keeps the template's comments.
pub fn with_base_url(yaml: &str, base_url: &str) -> String {
    yaml.lines()
        .map(|line| {
            if line.starts_with("base_url:") {
                // A debug-formatted string is a valid quoted YAML string, so a value
                // with odd characters cannot add extra YAML lines.
                format!("base_url: {base_url:?}\n")
            } else {
                format!("{line}\n")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gw_core::service::{Auth, ServiceConfig, validate_service_name};

    #[test]
    fn every_template_is_a_valid_service() {
        for template in TEMPLATES {
            validate_service_name(template.name).unwrap();
            ServiceConfig::parse(template.yaml)
                .unwrap_or_else(|e| panic!("{}: {e}", template.name));
        }
    }

    #[test]
    fn gemini_resets_on_pacific_time_and_uses_a_header() {
        let c = ServiceConfig::parse(find("gemini").unwrap().yaml).unwrap();
        assert_eq!(c.daily_reset.timezone.name(), "America/Los_Angeles");
        assert_eq!(
            c.auth,
            Auth::Header {
                name: "x-goog-api-key".into()
            }
        );
        assert_eq!(
            c.limits
                .for_resource(Some("gemini-3.5-flash-lite"))
                .requests_per_day,
            Some(500)
        );
    }

    #[test]
    fn gemini_limit_zero_rests_only_that_model() {
        use gw_core::policy::{Classifier, Outcome};
        use gw_core::service::{FailureReason, Scope};
        // Google's answer for a model with no free quota (gemini-2.5-flash, 2026-12-13),
        // while other models on the same key still worked.
        let body = r#"{"error": {"code": 429, "message": "Quota exceeded for quota metric 'API requests' and limit 'Request limit per minute for a region' of service 'generativelanguage.googleapis.com'", "details": [{"metadata": {"quota_limit_value": "0", "quota_limit": "ApiRequestsPerMinutePerProjectPerRegion"}}]}}"#;
        let c = ServiceConfig::parse(find("gemini").unwrap().yaml).unwrap();
        match Classifier::new(&c.errors)
            .unwrap()
            .classify(429, body, None)
        {
            Outcome::Failure(f) => {
                assert_eq!(f.reason, FailureReason::QuotaExhausted);
                assert_eq!(f.scope, Scope::KeyResource);
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn base_url_can_be_replaced_keeping_comments() {
        let yaml = with_base_url(find("openai").unwrap().yaml, "https://api.groq.com/openai");
        assert!(yaml.starts_with("# OpenAI"));
        let c = ServiceConfig::parse(&yaml).unwrap();
        assert_eq!(c.base_url, "https://api.groq.com/openai");
    }

    #[test]
    fn a_hostile_base_url_cannot_inject_settings() {
        let yaml = with_base_url(
            find("openai").unwrap().yaml,
            "https://a.com\nidempotent: false",
        );
        // Either rejected, or harmlessly folded into the URL; never a new setting.
        if let Ok(c) = ServiceConfig::parse(&yaml) {
            assert!(c.idempotent);
        }
    }
}
