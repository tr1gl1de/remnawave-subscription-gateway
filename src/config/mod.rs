//! Gateway configuration, parsed strictly from environment variables.
//!
//! Invalid values fail startup with a message naming the variable; they are never silently
//! replaced by defaults. Framework settings (`SERVER_*`, `APP_*`, `LOG_*`) stay with Laravel.
//!
//! The framework's own sections that the gateway adjusts live next to this file, as Laravel's
//! `#[config::section]` configuration files: `database.rs` and `redis.rs`.

mod database;
mod redis;

use std::collections::BTreeMap;
use std::time::Duration;

// `url::Url`, as the framework's HTTP transport re-exports it.
use laravel::http::client::reqwest::Url;

use crate::render::resolver::{Resolver, RuleSpec};

/// A problem with one environment variable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid environment variable {name}: {reason}")]
pub struct ConfigError {
    pub name: &'static str,
    pub reason: String,
}

/// Every problem found while reading the configuration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
pub struct ConfigErrors(pub Vec<ConfigError>);

/// What to do with a request whose HWID header is present but malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MalformedHwidPolicy {
    /// Proxy unchanged, as Remnawave ignores malformed HWIDs (default).
    Passthrough,
    /// Apply the block lookup to the raw value anyway.
    Enforce,
}

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub fail_open: bool,
    pub bind_host: String,
    pub subscription_port: u16,
    pub management_port: u16,
    pub upstream_url: Url,
    /// Optional path prefix in front of subscription routes, mirroring Remnawave's `CUSTOM_SUB_PREFIX`.
    pub subscription_path_prefix: Option<String>,
    pub database_url: Option<String>,
    pub redis_url: Option<String>,
    pub l1_ttl: Duration,
    pub l1_max_entries: u64,
    pub l2_ttl: Duration,
    pub valkey_timeout: Duration,
    pub database_timeout: Duration,
    pub database_max_connections: u32,
    pub lookup_deadline: Duration,
    pub upstream_connect_timeout: Duration,
    pub upstream_request_timeout: Duration,
    pub upstream_max_body_bytes: usize,
    pub breaker_failure_threshold: u32,
    pub breaker_cooldown: Duration,
    pub management_api_token: Option<String>,
    pub auto_migrate: bool,
    pub openapi_ui_enabled: bool,
    pub metrics_enabled: bool,
    /// Extra `Host` values the management listener accepts in production (besides loopback).
    pub management_trusted_hosts: Vec<String>,
    pub malformed_hwid: MalformedHwidPolicy,
    pub blocked_marker_header: bool,
    /// User-Agent rules evaluated before the built-in Remnawave defaults (`CLIENT_FORMAT_RULES`).
    pub client_format_rules: Vec<RuleSpec>,
}

/// The most rules `CLIENT_FORMAT_RULES` may hold.
pub const MAX_CLIENT_FORMAT_RULES: usize = 64;

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

struct Reader<'a> {
    lookup: Lookup<'a>,
    errors: Vec<ConfigError>,
}

impl Reader<'_> {
    fn raw(&self, name: &str) -> Option<String> {
        (self.lookup)(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    fn fail(&mut self, name: &'static str, reason: impl Into<String>) {
        self.errors.push(ConfigError {
            name,
            reason: reason.into(),
        });
    }

    fn bool(&mut self, name: &'static str, default: bool) -> bool {
        match self.raw(name) {
            None => default,
            Some(v) => match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => true,
                "false" | "0" | "no" | "off" => false,
                _ => {
                    self.fail(name, format!("expected true or false, got {v:?}"));
                    default
                }
            },
        }
    }

    fn number<T: std::str::FromStr + PartialOrd + Copy + std::fmt::Display>(
        &mut self,
        name: &'static str,
        default: T,
        min: T,
        max: T,
    ) -> T {
        match self.raw(name) {
            None => default,
            Some(v) => match v.parse::<T>() {
                Ok(n) if n >= min && n <= max => n,
                _ => {
                    self.fail(
                        name,
                        format!("expected a number from {min} to {max}, got {v:?}"),
                    );
                    default
                }
            },
        }
    }

    fn millis(&mut self, name: &'static str, default: u64, min: u64, max: u64) -> Duration {
        Duration::from_millis(self.number(name, default, min, max))
    }

    fn seconds(&mut self, name: &'static str, default: u64, min: u64, max: u64) -> Duration {
        Duration::from_secs(self.number(name, default, min, max))
    }
}

impl GatewayConfig {
    /// Read the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigErrors> {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// Read the configuration from a map, for tests.
    pub fn from_map(map: &BTreeMap<&str, &str>) -> Result<Self, ConfigErrors> {
        Self::from_lookup(&|name| map.get(name).map(|v| (*v).to_owned()))
    }

    pub fn from_lookup(lookup: Lookup<'_>) -> Result<Self, ConfigErrors> {
        let mut r = Reader {
            lookup,
            errors: Vec::new(),
        };

        let fail_open = r.bool("FAIL_OPEN_ENABLED", true);
        let bind_host = r.raw("BIND_HOST").unwrap_or_else(|| "127.0.0.1".to_owned());
        let subscription_port = r.number("SUBSCRIPTION_PORT", 3020u16, 1, u16::MAX);
        let management_port = r.number("MANAGEMENT_PORT", 3021u16, 1, u16::MAX);
        if subscription_port == management_port {
            r.fail("MANAGEMENT_PORT", "must differ from SUBSCRIPTION_PORT");
        }

        let upstream_raw = r
            .raw("REMNAWAVE_SUBSCRIPTION_URL")
            .unwrap_or_else(|| "http://remnawave-subscription-page:3010".to_owned());
        let upstream_url = match Url::parse(&upstream_raw) {
            Ok(url)
                if matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none() =>
            {
                url
            }
            _ => {
                r.fail(
                    "REMNAWAVE_SUBSCRIPTION_URL",
                    "expected an http(s) URL without credentials, query or fragment",
                );
                Url::parse("http://invalid.invalid").expect("static url")
            }
        };

        let subscription_path_prefix = match r.raw("SUBSCRIPTION_PATH_PREFIX") {
            None => None,
            Some(p) => {
                let p = p.trim_matches('/').to_owned();
                if p.is_empty() {
                    None
                } else if p.split('/').all(|seg| {
                    !seg.is_empty()
                        && seg
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
                }) {
                    Some(p)
                } else {
                    r.fail(
                        "SUBSCRIPTION_PATH_PREFIX",
                        "use letters, digits, '-', '_', '.', '~' and '/'",
                    );
                    None
                }
            }
        };

        let database_url = r.raw("DATABASE_URL");
        if let Some(url) = &database_url
            && !(url.starts_with("postgres://") || url.starts_with("postgresql://"))
        {
            r.fail(
                "DATABASE_URL",
                "expected a postgres:// or postgresql:// URL",
            );
        }
        let redis_url = r.raw("REDIS_URL");
        if let Some(url) = &redis_url
            && !(url.starts_with("redis://")
                || url.starts_with("rediss://")
                || url.starts_with("valkey://"))
        {
            r.fail(
                "REDIS_URL",
                "expected a redis://, rediss:// or valkey:// URL",
            );
        }

        let l1_ttl = r.seconds("L1_CACHE_TTL_SECONDS", 5, 0, 3600);
        let l1_max_entries = r.number("L1_CACHE_MAX_ENTRIES", 100_000u64, 0, 10_000_000);
        let l2_ttl = r.seconds("L2_CACHE_TTL_SECONDS", 60, 0, 86_400);
        let valkey_timeout = r.millis("VALKEY_TIMEOUT_MS", 100, 1, 10_000);
        let database_timeout = r.millis("DATABASE_TIMEOUT_MS", 200, 1, 30_000);
        let database_max_connections = r.number("DATABASE_MAX_CONNECTIONS", 5u32, 1, 200);
        let lookup_deadline = r.millis("LOOKUP_DEADLINE_MS", 300, 1, 30_000);
        let upstream_connect_timeout = r.millis("UPSTREAM_CONNECT_TIMEOUT_MS", 2_000, 1, 60_000);
        let upstream_request_timeout = r.millis("UPSTREAM_REQUEST_TIMEOUT_MS", 10_000, 1, 600_000);
        let upstream_max_body_bytes = r.number(
            "UPSTREAM_MAX_BODY_BYTES",
            1_048_576usize,
            1024,
            64 * 1_048_576,
        );
        let breaker_failure_threshold = r.number("CIRCUIT_BREAKER_FAILURES", 5u32, 1, 1000);
        let breaker_cooldown = r.millis("CIRCUIT_BREAKER_COOLDOWN_MS", 5_000, 1, 600_000);

        let management_api_token = r.raw("MANAGEMENT_API_TOKEN");
        if let Some(token) = &management_api_token
            && let Err(reason) = crate::auth::token::validate_bootstrap_token(token)
        {
            r.fail("MANAGEMENT_API_TOKEN", reason);
        }

        let auto_migrate = r.bool("AUTO_MIGRATE", true);
        let openapi_ui_enabled = r.bool("OPENAPI_UI_ENABLED", false);
        let metrics_enabled = r.bool("METRICS_ENABLED", true);
        let mut management_trusted_hosts = Vec::new();
        if let Some(list) = r.raw("MANAGEMENT_TRUSTED_HOSTS") {
            for host in list.split(',').map(str::trim).filter(|h| !h.is_empty()) {
                let plain = host.strip_prefix("*.").unwrap_or(host);
                if plain
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                    && !plain.is_empty()
                {
                    management_trusted_hosts.push(host.to_ascii_lowercase());
                } else {
                    r.fail("MANAGEMENT_TRUSTED_HOSTS", format!("invalid host {host:?}"));
                }
            }
        }
        let blocked_marker_header = r.bool("BLOCKED_MARKER_HEADER", true);
        let malformed_hwid = match r
            .raw("MALFORMED_HWID_POLICY")
            .map(|v| v.to_ascii_lowercase())
        {
            None => MalformedHwidPolicy::Passthrough,
            Some(v) if v == "passthrough" => MalformedHwidPolicy::Passthrough,
            Some(v) if v == "enforce" => MalformedHwidPolicy::Enforce,
            Some(v) => {
                r.fail(
                    "MALFORMED_HWID_POLICY",
                    format!("expected passthrough or enforce, got {v:?}"),
                );
                MalformedHwidPolicy::Passthrough
            }
        };

        let client_format_rules = match r.raw("CLIENT_FORMAT_RULES") {
            None => Vec::new(),
            Some(v) => match parse_client_format_rules(&v) {
                Ok(rules) => rules,
                Err(reason) => {
                    r.fail("CLIENT_FORMAT_RULES", reason);
                    Vec::new()
                }
            },
        };

        if !r.errors.is_empty() {
            return Err(ConfigErrors(r.errors));
        }

        Ok(Self {
            fail_open,
            bind_host,
            subscription_port,
            management_port,
            upstream_url,
            subscription_path_prefix,
            database_url,
            redis_url,
            l1_ttl,
            l1_max_entries,
            l2_ttl,
            valkey_timeout,
            database_timeout,
            database_max_connections,
            lookup_deadline,
            upstream_connect_timeout,
            upstream_request_timeout,
            upstream_max_body_bytes,
            breaker_failure_threshold,
            breaker_cooldown,
            management_api_token,
            auto_migrate,
            openapi_ui_enabled,
            metrics_enabled,
            management_trusted_hosts,
            malformed_hwid,
            blocked_marker_header,
            client_format_rules,
        })
    }

    /// A configuration for tests: no storage, fail-open, upstream at the given URL.
    pub fn for_tests(upstream: &str) -> Self {
        let mut map = BTreeMap::new();
        map.insert("REMNAWAVE_SUBSCRIPTION_URL", upstream);
        Self::from_map(&map).expect("test config")
    }
}

/// A JSON array of `{"pattern", "format"}` objects; every pattern must compile.
fn parse_client_format_rules(raw: &str) -> Result<Vec<RuleSpec>, String> {
    let rules: Vec<RuleSpec> = serde_json::from_str(raw).map_err(|e| {
        format!(
            "expected a JSON array of {{\"pattern\", \"format\"}} objects \
             (format: base64, raw, xray-json, mihomo, singbox): {e}"
        )
    })?;
    if rules.len() > MAX_CLIENT_FORMAT_RULES {
        return Err(format!("at most {MAX_CLIENT_FORMAT_RULES} rules"));
    }
    if rules.iter().any(|r| r.pattern.trim().is_empty()) {
        return Err("a rule has an empty pattern".into());
    }
    Resolver::with_rules(&rules)?;
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&'static str, &'static str)]) -> Result<GatewayConfig, ConfigErrors> {
        GatewayConfig::from_map(&pairs.iter().copied().collect())
    }

    #[test]
    fn defaults_are_fail_open_with_documented_knobs() {
        let c = parse(&[]).unwrap();
        assert!(c.fail_open);
        assert_eq!(c.subscription_port, 3020);
        assert_eq!(c.management_port, 3021);
        assert_eq!(
            c.upstream_url.as_str(),
            "http://remnawave-subscription-page:3010/"
        );
        assert_eq!(c.l1_ttl, Duration::from_secs(5));
        assert_eq!(c.l2_ttl, Duration::from_secs(60));
        assert_eq!(c.l1_max_entries, 100_000);
        assert_eq!(c.valkey_timeout, Duration::from_millis(100));
        assert_eq!(c.database_timeout, Duration::from_millis(200));
        assert_eq!(c.database_max_connections, 5);
        assert!(c.auto_migrate);
        assert!(!c.openapi_ui_enabled);
        assert_eq!(c.malformed_hwid, MalformedHwidPolicy::Passthrough);
    }

    #[test]
    fn fail_open_accepts_explicit_booleans() {
        assert!(!parse(&[("FAIL_OPEN_ENABLED", "false")]).unwrap().fail_open);
        assert!(!parse(&[("FAIL_OPEN_ENABLED", "0")]).unwrap().fail_open);
        assert!(parse(&[("FAIL_OPEN_ENABLED", "TRUE")]).unwrap().fail_open);
        // Empty means unset, so the default applies.
        assert!(parse(&[("FAIL_OPEN_ENABLED", "")]).unwrap().fail_open);
    }

    #[test]
    fn malformed_values_fail_startup_naming_every_variable() {
        let err = parse(&[
            ("FAIL_OPEN_ENABLED", "maybe"),
            ("SUBSCRIPTION_PORT", "70000"),
            ("REMNAWAVE_SUBSCRIPTION_URL", "ftp://x"),
            ("DATABASE_URL", "mysql://x"),
        ])
        .unwrap_err();
        let names: Vec<_> = err.0.iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            [
                "FAIL_OPEN_ENABLED",
                "SUBSCRIPTION_PORT",
                "REMNAWAVE_SUBSCRIPTION_URL",
                "DATABASE_URL"
            ]
        );
    }

    #[test]
    fn upstream_with_credentials_is_rejected() {
        assert!(parse(&[("REMNAWAVE_SUBSCRIPTION_URL", "http://u:p@host:1")]).is_err());
        assert!(parse(&[("REMNAWAVE_SUBSCRIPTION_URL", "https://sub.example.com/base")]).is_ok());
    }

    #[test]
    fn short_bootstrap_token_is_rejected() {
        assert!(parse(&[("MANAGEMENT_API_TOKEN", "short")]).is_err());
        let ok = "a".repeat(64);
        let map: BTreeMap<&str, &str> = [("MANAGEMENT_API_TOKEN", ok.as_str())]
            .into_iter()
            .collect();
        assert!(GatewayConfig::from_map(&map).is_ok());
    }

    #[test]
    fn trusted_hosts_are_parsed() {
        let c = parse(&[(
            "MANAGEMENT_TRUSTED_HOSTS",
            "gateway-api.example.com, *.example.org",
        )])
        .unwrap();
        assert_eq!(
            c.management_trusted_hosts,
            ["gateway-api.example.com", "*.example.org"]
        );
        assert!(parse(&[("MANAGEMENT_TRUSTED_HOSTS", "bad host")]).is_err());
    }

    #[test]
    fn client_format_rules_are_parsed_strictly() {
        use crate::render::{Format, Resolver};
        assert!(parse(&[]).unwrap().client_format_rules.is_empty());
        let c = parse(&[(
            "CLIENT_FORMAT_RULES",
            r#"[{"pattern":"^happ","format":"xray-json"},{"pattern":"^v2raytun","format":"raw"}]"#,
        )])
        .unwrap();
        assert_eq!(c.client_format_rules.len(), 2);
        let r = Resolver::with_rules(&c.client_format_rules).unwrap();
        assert_eq!(r.resolve(None, "Happ/3.1.0"), Format::XrayJson);
        assert_eq!(r.resolve(None, "v2RayTun/1.0"), Format::Raw);
        assert_eq!(r.resolve(None, "mihomo/1.19"), Format::Mihomo);
        for bad in [
            "not json",
            r#"{"pattern":"^a","format":"raw"}"#,
            r#"[{"pattern":"(","format":"raw"}]"#,
            r#"[{"pattern":"^a","format":"yaml"}]"#,
            r#"[{"pattern":"^a","format":"raw","extra":1}]"#,
            r#"[{"pattern":"","format":"raw"}]"#,
        ] {
            let err = parse(&[("CLIENT_FORMAT_RULES", bad)]).unwrap_err();
            assert_eq!(err.0[0].name, "CLIENT_FORMAT_RULES", "{bad}");
        }
    }

    #[test]
    fn same_ports_are_rejected() {
        assert!(parse(&[("SUBSCRIPTION_PORT", "4000"), ("MANAGEMENT_PORT", "4000")]).is_err());
    }

    #[test]
    fn prefix_is_normalised() {
        assert_eq!(
            parse(&[("SUBSCRIPTION_PATH_PREFIX", "/sub/")])
                .unwrap()
                .subscription_path_prefix
                .as_deref(),
            Some("sub")
        );
        assert!(parse(&[("SUBSCRIPTION_PATH_PREFIX", "a b")]).is_err());
    }
}
