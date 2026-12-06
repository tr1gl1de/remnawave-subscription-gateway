//! Chooses the placeholder format and client family for a request.
//!
//! Order: an explicit Remnawave format suffix in the path, then configured rules, then the
//! built-in rules that mirror Remnawave 3.x's default response rules (SRR), then Base64.

use laravel::validation::regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    /// Standard Base64 of a URI list (Remnawave `XRAY_BASE64`).
    Base64,
    /// A plain URI list.
    Raw,
    /// An array of full Xray configurations (Remnawave `json` / `v2ray-json`).
    XrayJson,
    /// A Mihomo / Clash Meta YAML profile (Remnawave `mihomo`, `clash`, `stash`).
    Mihomo,
    /// A sing-box JSON configuration (Remnawave `singbox`).
    Singbox,
}

impl Format {
    /// Map a Remnawave `clientType` path suffix. Unknown suffixes are not subscription paths.
    pub fn from_suffix(suffix: &str) -> Option<Self> {
        match suffix {
            "json" | "v2ray-json" => Some(Self::XrayJson),
            "mihomo" | "clash" | "stash" => Some(Self::Mihomo),
            "singbox" => Some(Self::Singbox),
            _ => None,
        }
    }
}

/// Client families whose documented headers we emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientFamily {
    Happ,
    Incy,
    OneXray,
    Other,
}

impl ClientFamily {
    pub fn from_user_agent(ua: &str) -> Self {
        let lower = ua.to_ascii_lowercase();
        if lower.starts_with("incy") {
            Self::Incy
        } else if lower.contains("happ") {
            Self::Happ
        } else if lower.contains("onexray") {
            Self::OneXray
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    /// Case-insensitive regular expression tested against `User-Agent`.
    pub pattern: String,
    pub format: Format,
}

#[derive(Debug, Clone)]
struct Rule {
    re: Regex,
    format: Format,
}

#[derive(Debug, Clone)]
pub struct Resolver {
    rules: Vec<Rule>,
}

fn ci(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .expect("valid built-in regex")
}

impl Default for Resolver {
    fn default() -> Self {
        Self::with_rules(&[]).expect("built-in rules")
    }
}

impl Resolver {
    /// Configured rules are evaluated before the built-in Remnawave defaults.
    pub fn with_rules(custom: &[RuleSpec]) -> Result<Self, String> {
        let mut rules = Vec::new();
        for r in custom {
            let re = RegexBuilder::new(&r.pattern)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| format!("invalid pattern {:?}: {e}", r.pattern))?;
            rules.push(Rule {
                re,
                format: r.format,
            });
        }
        // Remnawave 3.x default SRR (prisma/seed/default/response-rules.ts), in order.
        rules.push(Rule {
            re: ci(r"^(?:flclash|rabbit|flowvy|murge|mihomo|prizrak-box|koala-clash|clash(?:-verge|-nyanpasu|x meta|[-.]?meta))"),
            format: Format::Mihomo,
        });
        rules.push(Rule {
            re: ci(r"^stash"),
            format: Format::Mihomo,
        });
        rules.push(Rule {
            re: ci(r"^sfa|sfi|sfm|sft|karing|singbox"),
            format: Format::Singbox,
        });
        rules.push(Rule {
            re: ci(r"^clash"),
            format: Format::Mihomo,
        });
        Ok(Self { rules })
    }

    pub fn resolve(&self, suffix_format: Option<Format>, user_agent: &str) -> Format {
        if let Some(f) = suffix_format {
            return f;
        }
        self.rules
            .iter()
            .find(|r| r.re.is_match(user_agent))
            .map_or(Format::Base64, |r| r.format)
    }
}

/// Remnawave's subscription page treats these User-Agent keywords as browsers and serves HTML.
pub fn is_browser(user_agent: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "Mozilla",
        "Chrome",
        "Safari",
        "Firefox",
        "Opera",
        "Edge",
        "TelegramBot",
        "WhatsApp",
        "facebookexternalhit",
        "SteamChat",
    ];
    KEYWORDS.iter().any(|k| user_agent.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_wins_over_user_agent() {
        let r = Resolver::default();
        assert_eq!(
            r.resolve(Some(Format::XrayJson), "mihomo/1.19"),
            Format::XrayJson
        );
    }

    #[test]
    fn default_rules_follow_remnawave() {
        let r = Resolver::default();
        assert_eq!(r.resolve(None, "mihomo/1.19.0"), Format::Mihomo);
        assert_eq!(r.resolve(None, "FlClash/v0.8"), Format::Mihomo);
        assert_eq!(r.resolve(None, "clash-verge/v2"), Format::Mihomo);
        assert_eq!(r.resolve(None, "Stash/2.0"), Format::Mihomo);
        assert_eq!(r.resolve(None, "SFA/1.11"), Format::Singbox);
        assert_eq!(r.resolve(None, "Happ/3.1.0"), Format::Base64);
        assert_eq!(r.resolve(None, "v2rayN/7.0 OneXray/1.0"), Format::Base64);
        assert_eq!(r.resolve(None, ""), Format::Base64);
        assert_eq!(r.resolve(None, "something-unknown"), Format::Base64);
    }

    #[test]
    fn custom_rules_first_and_invalid_rejected() {
        let r = Resolver::with_rules(&[RuleSpec {
            pattern: "^happ".into(),
            format: Format::XrayJson,
        }])
        .unwrap();
        assert_eq!(r.resolve(None, "Happ/3.1.0"), Format::XrayJson);
        assert!(
            Resolver::with_rules(&[RuleSpec {
                pattern: "(".into(),
                format: Format::Raw
            }])
            .is_err()
        );
    }

    #[test]
    fn suffixes() {
        assert_eq!(Format::from_suffix("json"), Some(Format::XrayJson));
        assert_eq!(Format::from_suffix("v2ray-json"), Some(Format::XrayJson));
        assert_eq!(Format::from_suffix("stash"), Some(Format::Mihomo));
        assert_eq!(Format::from_suffix("singbox"), Some(Format::Singbox));
        assert_eq!(Format::from_suffix("info"), None);
    }

    #[test]
    fn families_and_browsers() {
        assert_eq!(
            ClientFamily::from_user_agent("Happ/3.1.0/ios"),
            ClientFamily::Happ
        );
        assert_eq!(
            ClientFamily::from_user_agent("INCY/1.2/android"),
            ClientFamily::Incy
        );
        assert_eq!(
            ClientFamily::from_user_agent("v2rayN/1.0 OneXray/2.0"),
            ClientFamily::OneXray
        );
        assert!(is_browser("Mozilla/5.0"));
        assert!(!is_browser("Happ/3.1.0"));
    }
}
