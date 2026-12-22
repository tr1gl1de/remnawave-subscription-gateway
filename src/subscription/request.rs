//! Which requests the hot path evaluates. Pure functions over the request head, so they are
//! unit-testable without a listener.

use laravel::axum::http::{HeaderMap, Method, header};
use percent_encoding::percent_decode_str;

use crate::config::{GatewayConfig, MalformedHwidPolicy};
use crate::domain::{DeviceKey, is_valid_hwid};
use crate::proxy::parse_subscription_path;
use crate::render::Format;
use crate::render::resolver::is_browser;

/// The HWID header Remnawave reads. Header names are case-insensitive.
pub const HWID_HEADER: &str = "x-hwid";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluated {
    pub key: DeviceKey,
    /// The format named by the path suffix, if any.
    pub format: Option<Format>,
    pub user_agent: String,
    /// The HWID was malformed and `MALFORMED_HWID_POLICY=enforce` evaluates it anyway.
    pub malformed_hwid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Classified {
    /// Proxy unchanged.
    Passthrough {
        malformed_hwid: bool,
    },
    Evaluate(Evaluated),
}

const PASS: Classified = Classified::Passthrough {
    malformed_hwid: false,
};

/// Decide whether a request is evaluated by the policy engine.
pub fn classify(
    config: &GatewayConfig,
    method: &Method,
    raw_path: &str,
    headers: &HeaderMap,
) -> Classified {
    if method != Method::GET && method != Method::HEAD {
        return PASS;
    }
    let Some(path) = routable_path(raw_path, config.subscription_path_prefix.as_deref()) else {
        return PASS;
    };
    let Some(sub) = parse_subscription_path(&path, config.subscription_path_prefix.as_deref())
    else {
        return PASS;
    };

    let user_agent = joined(headers, header::USER_AGENT.as_str());
    if is_browser(&user_agent) {
        return PASS;
    }

    let values: Vec<_> = headers.get_all(HWID_HEADER).iter().collect();
    let (hwid, malformed) = match values.as_slice() {
        [] => return PASS,
        [one] => match one.to_str() {
            Ok(v) if is_valid_hwid(v) => (v.to_owned(), false),
            _ => (joined(headers, HWID_HEADER), true),
        },
        // Node joins repeated headers with ", ", so Remnawave sees a malformed value.
        _ => (joined(headers, HWID_HEADER), true),
    };
    if malformed && config.malformed_hwid == MalformedHwidPolicy::Passthrough {
        return Classified::Passthrough {
            malformed_hwid: true,
        };
    }
    Classified::Evaluate(Evaluated {
        key: DeviceKey::new(sub.short_id, hwid),
        format: sub.format,
        user_agent,
        malformed_hwid: malformed,
    })
}

/// A subscription request without a usable HWID, or from a browser: proxied unless the
/// subscription is locked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anonymous {
    pub short_id: String,
    pub format: Option<Format>,
    pub user_agent: String,
    pub browser: bool,
}

/// The subscription a [`Classified::Passthrough`] request asks for, or `None` when it asks for
/// something else (an asset, another method, the management path).
pub fn anonymous(
    config: &GatewayConfig,
    method: &Method,
    raw_path: &str,
    headers: &HeaderMap,
) -> Option<Anonymous> {
    if method != Method::GET && method != Method::HEAD {
        return None;
    }
    let prefix = config.subscription_path_prefix.as_deref();
    let sub = parse_subscription_path(&routable_path(raw_path, prefix)?, prefix)?;
    let user_agent = joined(headers, header::USER_AGENT.as_str());
    Some(Anonymous {
        short_id: sub.short_id,
        format: sub.format,
        browser: is_browser(&user_agent),
        user_agent,
    })
}

/// Every value of a header, joined as Node.js joins repeated headers. Non-UTF-8 bytes are
/// replaced, which can only make a value malformed.
fn joined(headers: &HeaderMap, name: &str) -> String {
    headers
        .get_all(name)
        .iter()
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The path as the upstream's router sees it: each segment percent-decoded (Express decodes route
/// parameters), and the optional prefix matched case-insensitively (Express routes are). Returns
/// `None` when a decoded segment is not valid UTF-8 or contains a `/`, which no subscription route
/// matches.
fn routable_path(raw: &str, prefix: Option<&str>) -> Option<String> {
    let mut segments = Vec::new();
    for seg in raw.split('/') {
        let decoded = percent_decode_str(seg).decode_utf8().ok()?;
        if decoded.contains('/') {
            return None;
        }
        segments.push(decoded.into_owned());
    }
    if let Some(prefix) = prefix {
        let wanted: Vec<&str> = prefix.split('/').collect();
        // segments[0] is the empty string before the leading '/'.
        if segments.len() > wanted.len()
            && segments[1..=wanted.len()]
                .iter()
                .zip(&wanted)
                .all(|(have, want)| have.eq_ignore_ascii_case(want))
        {
            for (i, want) in wanted.iter().enumerate() {
                segments[i + 1] = (*want).to_owned();
            }
        }
    }
    Some(segments.join("/"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use laravel::axum::http::HeaderValue;

    use super::*;

    const HWID: &str = "synthetic-device-01";

    fn config(pairs: &[(&str, &str)]) -> GatewayConfig {
        let mut map: BTreeMap<&str, &str> = pairs.iter().copied().collect();
        map.insert("REMNAWAVE_SUBSCRIPTION_URL", "http://upstream.invalid:3010");
        GatewayConfig::from_map(&map).unwrap()
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                laravel::axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    fn evaluated(c: Classified) -> Evaluated {
        match c {
            Classified::Evaluate(e) => e,
            other => panic!("expected evaluation, got {other:?}"),
        }
    }

    #[test]
    fn subscription_get_with_hwid_is_evaluated() {
        let c = config(&[]);
        let e = evaluated(classify(
            &c,
            &Method::GET,
            "/synthetic123/mihomo",
            &headers(&[("X-HWID", HWID), ("user-agent", "Happ/1.0")]),
        ));
        assert_eq!(e.key, DeviceKey::new("synthetic123", HWID));
        assert_eq!(e.format, Some(Format::Mihomo));
        assert_eq!(e.user_agent, "Happ/1.0");
        assert!(!e.malformed_hwid);
    }

    #[test]
    fn other_requests_pass_through() {
        let c = config(&[]);
        let h = headers(&[("x-hwid", HWID)]);
        assert_eq!(classify(&c, &Method::POST, "/synthetic123", &h), PASS);
        assert_eq!(classify(&c, &Method::GET, "/assets/app.js", &h), PASS);
        assert_eq!(classify(&c, &Method::GET, "/synthetic123/info", &h), PASS);
        assert_eq!(
            classify(&c, &Method::GET, "/synthetic123", &HeaderMap::new()),
            PASS
        );
        let browser = headers(&[("x-hwid", HWID), ("user-agent", "Mozilla/5.0")]);
        assert_eq!(classify(&c, &Method::GET, "/synthetic123", &browser), PASS);
    }

    #[test]
    fn malformed_hwid_follows_the_policy() {
        let short = headers(&[("x-hwid", "short")]);
        let twice = headers(&[("x-hwid", HWID), ("x-hwid", HWID)]);
        let c = config(&[]);
        let malformed = Classified::Passthrough {
            malformed_hwid: true,
        };
        assert_eq!(
            classify(&c, &Method::GET, "/synthetic123", &short),
            malformed
        );
        assert_eq!(
            classify(&c, &Method::GET, "/synthetic123", &twice),
            malformed
        );

        let enforce = config(&[("MALFORMED_HWID_POLICY", "enforce")]);
        let e = evaluated(classify(&enforce, &Method::GET, "/synthetic123", &twice));
        assert!(e.malformed_hwid);
        assert_eq!(e.key.hwid, format!("{HWID}, {HWID}"));
    }

    #[test]
    fn encoded_and_case_variant_paths_cannot_evade_evaluation() {
        let c = config(&[("SUBSCRIPTION_PATH_PREFIX", "sub")]);
        let h = headers(&[("x-hwid", HWID)]);
        let e = evaluated(classify(&c, &Method::GET, "/SUB/synthetic%31%32%33", &h));
        assert_eq!(e.key.short_id, "synthetic123");
        assert_eq!(classify(&c, &Method::GET, "/sub/a%2Fb", &h), PASS);
        assert_eq!(classify(&c, &Method::GET, "/synthetic123", &h), PASS);
    }
}
