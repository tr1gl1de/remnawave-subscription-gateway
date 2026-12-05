//! Transparent reverse proxy to the fixed Remnawave subscription upstream.
//!
//! The transport is the `reqwest` crate that the framework's HTTP client is built on, used through
//! its re-export `laravel::http::client::reqwest`. The framework's `Client` itself doesn't fit a
//! transparent proxy (ADR 0002): it needs an application context per request, sets a default
//! `User-Agent`, replaces repeated headers, accepts only UTF-8 header values, and records the
//! full request URL, which holds the subscription short ID, in its tracing span.

use std::time::Duration;

use laravel::axum::body::Body;
use laravel::axum::http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header,
};
use laravel::http::client::reqwest::{self, Url};
use laravel::stream::TryStreamExt as _;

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
    /// Build the shared, pooled upstream client.
    ///
    /// Call it after the Laravel application is created: building the application installs
    /// rustls's `ring` crypto provider for the process, which the framework's reqwest (built with
    /// `rustls-no-provider`) needs even for plain HTTP.
    pub fn new(
        base: Url,
        connect_timeout: Duration,
        request_timeout: Duration,
        max_body: usize,
    ) -> Self {
        let client = reqwest::Client::builder()
            // Redirects go back to the client unchanged, never followed by the gateway.
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            // Bodies pass through as encoded. These hold even if another crate in the build
            // enables reqwest's decompression features.
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(connect_timeout)
            // Total: from sending the request to the end of the streamed response body.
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
            let bytes = laravel::axum::body::to_bytes(body, self.max_body)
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
    use std::net::SocketAddr;

    use laravel::axum::Router;
    use laravel::axum::routing::any;
    use laravel::stream::StreamExt as _;

    use super::*;

    /// Building a Laravel application installs the process's rustls provider, as `main` does
    /// before it builds the upstream client.
    fn install_tls_provider() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let _ = laravel::Application::configure()
                .replace_env(laravel::config::Env::default())
                .try_create();
        });
    }

    fn upstream(base: &str, total: Duration) -> Upstream {
        install_tls_provider();
        Upstream::new(
            Url::parse(base).unwrap(),
            Duration::from_secs(1),
            total,
            1024,
        )
    }

    /// A mock Remnawave subscription page on a loopback port.
    async fn mock_upstream(release: Option<tokio::sync::oneshot::Receiver<()>>) -> SocketAddr {
        let release = std::sync::Arc::new(std::sync::Mutex::new(release));
        let app = Router::new()
            .route(
                "/echo/{*rest}",
                any(async |req: Request<Body>| {
                    let mut lines = vec![
                        format!("method={}", req.method()),
                        format!("uri={}", req.uri()),
                    ];
                    for (k, v) in req.headers() {
                        lines.push(format!("{k}={}", v.to_str().unwrap_or("<bin>")));
                    }
                    let body = laravel::axum::body::to_bytes(req.into_body(), 4096)
                        .await
                        .unwrap();
                    lines.push(format!("body={}", String::from_utf8_lossy(&body)));
                    lines.join("\n")
                }),
            )
            .route(
                "/redirect",
                any(async || {
                    let mut r = Response::new(Body::empty());
                    *r.status_mut() = StatusCode::FOUND;
                    r.headers_mut().insert(
                        header::LOCATION,
                        HeaderValue::from_static("http://evil.example.com/"),
                    );
                    r
                }),
            )
            .route(
                "/gzip",
                any(async || {
                    let mut r = Response::new(Body::from(&b"\x1f\x8bnot-really-gzip"[..]));
                    r.headers_mut()
                        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                    r.headers_mut()
                        .insert(header::CONNECTION, HeaderValue::from_static("x-hop"));
                    r.headers_mut()
                        .insert("x-hop", HeaderValue::from_static("1"));
                    r
                }),
            )
            .route(
                "/slow",
                any(async || {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    "late"
                }),
            )
            .route(
                "/stream",
                any(async move || {
                    let release = release.lock().unwrap().take();
                    let chunks = laravel::stream::stream! {
                        yield Ok::<_, std::io::Error>(laravel::axum::body::Bytes::from_static(b"first;"));
                        if let Some(release) = release {
                            let _ = release.await;
                        }
                        yield Ok(laravel::axum::body::Bytes::from_static(b"second"));
                    };
                    Body::from_stream(chunks)
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { laravel::axum::serve(listener, app).await.unwrap() });
        addr
    }

    async fn text(r: Response<Body>) -> String {
        let b = laravel::axum::body::to_bytes(r.into_body(), 1 << 20)
            .await
            .unwrap();
        String::from_utf8_lossy(&b).into_owned()
    }

    #[tokio::test]
    async fn forwards_method_path_query_body_and_original_host() {
        let addr = mock_upstream(None).await;
        let u = upstream(&format!("http://{addr}"), Duration::from_secs(5));
        let req = Request::builder()
            .method(Method::POST)
            .uri("/echo/synthetic123?x=1&y=two")
            .header(header::HOST, "sub.example.com")
            .header(header::CONTENT_TYPE, "text/plain")
            .header("x-hwid", "synthetic-device-01")
            .header(header::CONNECTION, "keep-alive, x-secret-hop")
            .header("x-secret-hop", "1")
            .header(header::IF_NONE_MATCH, "\"etag\"")
            .body(Body::from("payload"))
            .unwrap();
        let r = u.forward(req, true).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let t = text(r).await;
        assert!(t.contains("method=POST"), "{t}");
        assert!(t.contains("uri=/echo/synthetic123?x=1&y=two"), "{t}");
        assert!(t.contains("host=sub.example.com"), "{t}");
        assert!(t.contains("x-hwid=synthetic-device-01"), "{t}");
        assert!(t.contains("body=payload"), "{t}");
        assert!(!t.contains("x-secret-hop"), "{t}");
        assert!(!t.contains("if-none-match"), "{t}");
        // No client-chosen User-Agent is invented.
        assert!(!t.to_ascii_lowercase().contains("user-agent"), "{t}");
    }

    #[tokio::test]
    async fn redirects_are_returned_not_followed() {
        let addr = mock_upstream(None).await;
        let u = upstream(&format!("http://{addr}"), Duration::from_secs(5));
        let req = Request::builder()
            .uri("/redirect")
            .body(Body::empty())
            .unwrap();
        let r = u.forward(req, false).await.unwrap();
        assert_eq!(r.status(), StatusCode::FOUND);
        assert_eq!(r.headers()[header::LOCATION], "http://evil.example.com/");
    }

    #[tokio::test]
    async fn encoded_bodies_pass_through_and_hop_headers_are_stripped() {
        let addr = mock_upstream(None).await;
        let u = upstream(&format!("http://{addr}"), Duration::from_secs(5));
        let req = Request::builder()
            .uri("/gzip")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::empty())
            .unwrap();
        let r = u.forward(req, false).await.unwrap();
        assert_eq!(r.headers()[header::CONTENT_ENCODING], "gzip");
        assert!(r.headers().get("x-hop").is_none());
        assert!(r.headers().get(header::CONNECTION).is_none());
        let b = laravel::axum::body::to_bytes(r.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(&b[..], b"\x1f\x8bnot-really-gzip");
    }

    #[tokio::test]
    async fn responses_stream_before_the_upstream_finishes() {
        let (release, wait) = tokio::sync::oneshot::channel();
        let addr = mock_upstream(Some(wait)).await;
        let u = upstream(&format!("http://{addr}"), Duration::from_secs(5));
        let req = Request::builder()
            .uri("/stream")
            .body(Body::empty())
            .unwrap();
        let r = u.forward(req, false).await.unwrap();
        let mut body = r.into_body().into_data_stream();
        // The upstream holds the second chunk until released, so this only passes if the
        // first chunk is forwarded without buffering the whole body.
        let first = tokio::time::timeout(Duration::from_secs(2), body.next())
            .await
            .expect("first chunk streamed")
            .unwrap()
            .unwrap();
        assert_eq!(&first[..], b"first;");
        release.send(()).unwrap();
        let second = body.next().await.unwrap().unwrap();
        assert_eq!(&second[..], b"second");
    }

    #[tokio::test]
    async fn total_timeout_is_enforced() {
        let addr = mock_upstream(None).await;
        let u = upstream(&format!("http://{addr}"), Duration::from_millis(200));
        let req = Request::builder().uri("/slow").body(Body::empty()).unwrap();
        let started = std::time::Instant::now();
        let e = u.forward(req, false).await.unwrap_err();
        assert!(matches!(e, ProxyError::Timeout), "{e:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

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
        install_tls_provider();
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
