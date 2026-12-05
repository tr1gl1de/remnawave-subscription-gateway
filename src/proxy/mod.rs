//! Transparent reverse proxy to the fixed Remnawave subscription upstream.

use std::time::Duration;

use axum::body::Body;
use axum::http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header,
};
use futures_util::TryStreamExt as _;
use url::Url;

use crate::render::Format;

/// Headers that apply to a single connection and must not be forwarded (RFC 9110 §7.6.1).
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Conditional request headers dropped on evaluated subscription refreshes, so the upstream
/// always answers with a full body and a refresh after unblock replaces the placeholders.
const CONDITIONAL: &[HeaderName] = &[
    header::IF_NONE_MATCH,
    header::IF_MODIFIED_SINCE,
    header::IF_MATCH,
    header::IF_UNMODIFIED_SINCE,
    header::IF_RANGE,
];

/// A parsed Remnawave subscription path: `/{prefix}/{shortId}[/{clientType}]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionPath {
    pub short_id: String,
    pub format: Option<Format>,
}

/// Recognise a subscription path exactly as Remnawave's subscription page routes it.
pub fn parse_subscription_path(path: &str, prefix: Option<&str>) -> Option<SubscriptionPath> {
    let mut rest = path.strip_prefix('/')?;
    if let Some(p) = prefix {
        rest = rest.strip_prefix(p)?.strip_prefix('/')?;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let mut parts = rest.split('/');
    let short_id = parts.next()?;
    let suffix = parts.next();
    if parts.next().is_some() || !crate::domain::is_valid_short_id(short_id) {
        return None;
    }
    let format = match suffix {
        None => None,
        Some(s) => Some(Format::from_suffix(s)?),
    };
    Some(SubscriptionPath {
        short_id: short_id.to_owned(),
        format,
    })
}

/// Remove hop-by-hop headers, including any named by `Connection`.
pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let nominated: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();
    for name in nominated {
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        headers.remove(*name);
    }
}

pub fn strip_conditional(headers: &mut HeaderMap) {
    for name in CONDITIONAL {
        headers.remove(name);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("request body too large")]
    BodyTooLarge,
    #[error("invalid upstream target")]
    InvalidTarget,
    #[error("upstream timed out")]
    Timeout,
    #[error("upstream unavailable")]
    Unavailable,
}

impl ProxyError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BodyTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::InvalidTarget => StatusCode::BAD_REQUEST,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::Unavailable => StatusCode::BAD_GATEWAY,
        }
    }
}

pub struct Upstream {
    base: Url,
    client: reqwest::Client,
    max_body: usize,
}

impl Upstream {
    pub fn new(
        base: Url,
        connect_timeout: Duration,
        request_timeout: Duration,
        max_body: usize,
    ) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .pool_idle_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(64)
            .no_proxy()
            .build()
            .expect("http client");
        Self {
            base,
            client,
            max_body,
        }
    }

    /// Build the upstream URL from the fixed base and the request's path and query only.
    /// The request's authority is never used, so clients cannot choose the upstream.
    pub fn target(&self, path_and_query: &str) -> Result<Url, ProxyError> {
        if !path_and_query.starts_with('/') || path_and_query.starts_with("//") {
            return Err(ProxyError::InvalidTarget);
        }
        let mut s = self.base.as_str().trim_end_matches('/').to_owned();
        s.push_str(path_and_query);
        let url = Url::parse(&s).map_err(|_| ProxyError::InvalidTarget)?;
        if url.scheme() != self.base.scheme()
            || url.host() != self.base.host()
            || url.port() != self.base.port()
        {
            return Err(ProxyError::InvalidTarget);
        }
        Ok(url)
    }

    /// Forward a request and stream the response back.
    pub async fn forward(
        &self,
        req: Request<Body>,
        drop_conditionals: bool,
    ) -> Result<Response<Body>, ProxyError> {
        let (parts, body) = req.into_parts();
        let pq = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let url = self.target(pq)?;

        let mut headers = parts.headers;
        strip_hop_by_hop(&mut headers);
        if drop_conditionals {
            strip_conditional(&mut headers);
        }
        headers.remove(header::CONTENT_LENGTH);

        let has_body = !matches!(
            parts.method,
            Method::GET | Method::HEAD | Method::OPTIONS | Method::DELETE
        ) || headers.contains_key(header::CONTENT_TYPE);
        let mut builder = self.client.request(parts.method, url).headers(headers);
        if has_body {
            let bytes = axum::body::to_bytes(body, self.max_body)
                .await
                .map_err(|_| ProxyError::BodyTooLarge)?;
            builder = builder.body(bytes);
        }

        let upstream = builder.send().await.map_err(|e| {
            if e.is_timeout() {
                ProxyError::Timeout
            } else {
                ProxyError::Unavailable
            }
        })?;

        let status = upstream.status();
        let mut out_headers = upstream.headers().clone();
        strip_hop_by_hop(&mut out_headers);
        let stream = upstream.bytes_stream().map_err(std::io::Error::other);
        let mut response = Response::new(Body::from_stream(stream));
        *response.status_mut() = status;
        *response.headers_mut() = out_headers;
        Ok(response)
    }
}

/// A minimal response with no caching, for gateway-generated errors.
pub fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    let mut r = Response::new(Body::from(text));
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_paths_follow_remnawave_routes() {
        let p = parse_subscription_path("/synthetic123", None).unwrap();
        assert_eq!(
            p,
            SubscriptionPath {
                short_id: "synthetic123".into(),
                format: None
            }
        );
        let p = parse_subscription_path("/synthetic123/mihomo", None).unwrap();
        assert_eq!(p.format, Some(Format::Mihomo));
        assert!(parse_subscription_path("/synthetic123/info", None).is_none());
        assert!(parse_subscription_path("/assets/app.js", None).is_none());
        assert!(parse_subscription_path("/a/b/c", None).is_none());
        assert!(parse_subscription_path("/", None).is_none());
        assert!(parse_subscription_path("/syn%2Fthetic", None).is_none());
        assert_eq!(
            parse_subscription_path("/sub/synthetic123/json", Some("sub"))
                .unwrap()
                .format,
            Some(Format::XrayJson)
        );
        assert!(parse_subscription_path("/synthetic123", Some("sub")).is_none());
        assert!(parse_subscription_path("/subx/synthetic123", Some("sub")).is_none());
    }

    #[test]
    fn hop_by_hop_and_nominated_headers_are_removed() {
        let mut h = HeaderMap::new();
        h.insert(
            "connection",
            HeaderValue::from_static("keep-alive, x-secret-hop"),
        );
        h.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        h.insert("x-secret-hop", HeaderValue::from_static("1"));
        h.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        h.insert("upgrade", HeaderValue::from_static("websocket"));
        h.insert("x-hwid", HeaderValue::from_static("synthetic-device-01"));
        h.insert("user-agent", HeaderValue::from_static("Happ/1"));
        strip_hop_by_hop(&mut h);
        let names: Vec<_> = h.keys().map(|k| k.as_str()).collect();
        assert_eq!(names, ["x-hwid", "user-agent"]);
    }

    #[test]
    fn target_cannot_escape_the_upstream() {
        let u = Upstream::new(
            Url::parse("http://remnawave-subscription-page:3010").unwrap(),
            Duration::from_secs(1),
            Duration::from_secs(1),
            1024,
        );
        assert_eq!(
            u.target("/abc?x=1").unwrap().as_str(),
            "http://remnawave-subscription-page:3010/abc?x=1"
        );
        assert!(u.target("//evil.example.com/x").is_err());
        assert!(u.target("http://evil.example.com/").is_err());
        assert!(u.target("@evil.example.com/").is_err());
        let based = Upstream::new(
            Url::parse("https://sub.example.com/base/").unwrap(),
            Duration::from_secs(1),
            Duration::from_secs(1),
            1024,
        );
        assert_eq!(
            based.target("/abc").unwrap().as_str(),
            "https://sub.example.com/base/abc"
        );
    }
}
