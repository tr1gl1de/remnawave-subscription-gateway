//! The subscription listener end to end over loopback: a mock Remnawave subscription page, fake
//! storage behind the real policy engine, and the real router on a real socket.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::clock::SystemClock;
use app::config::GatewayConfig;
use app::domain::{ActiveBlock, DeviceKey};
use app::policy::{BlockSource, PolicyEngine, PolicySettings, StoreError};
use app::services::gateway::Gateway;
use async_trait::async_trait;
use base64::Engine as _;
use laravel::axum::Router;
use laravel::axum::body::Body;
use laravel::axum::http::{HeaderValue, Request, Response, StatusCode, header};
use laravel::http::client::reqwest;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::json;

const SHORT: &str = "synthetic123";
const HWID: &str = "synthetic-device-01";
const UPSTREAM_BODY: &str = "real-upstream-subscription";
const ETAG: &str = "\"upstream-v1\"";

fn key() -> DeviceKey {
    DeviceKey::new(SHORT, HWID)
}

/// Building a Laravel application installs the process's rustls provider (see `Upstream::new`).
fn install_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .try_create();
    });
}

#[derive(Default)]
struct FakeSource {
    blocks: Mutex<HashMap<DeviceKey, ActiveBlock>>,
    epoch: AtomicU64,
    down: AtomicBool,
}

#[async_trait]
impl BlockSource for FakeSource {
    async fn find_active(
        &self,
        key: &DeviceKey,
        now: Timestamp,
    ) -> Result<Option<ActiveBlock>, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(self
            .blocks
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .filter(|b| b.is_active_at(now)))
    }

    async fn decision_epoch(&self) -> Result<u64, StoreError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("down".into()));
        }
        Ok(self.epoch.load(Ordering::SeqCst))
    }
}

/// A mock Remnawave subscription page that counts hits and honours `If-None-Match`.
struct Mock {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
}

async fn mock_upstream() -> Mock {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let app = Router::new().fallback(async move |req: Request<Body>| {
        counter.fetch_add(1, Ordering::SeqCst);
        let mut r = if req
            .headers()
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v == ETAG)
        {
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::NOT_MODIFIED;
            r
        } else {
            let seen: Vec<String> = req
                .headers()
                .iter()
                .map(|(k, v)| format!("{k}={}", v.to_str().unwrap_or("")))
                .collect();
            Response::new(Body::from(format!(
                "{UPSTREAM_BODY}\nmethod={}\nuri={}\n{}",
                req.method(),
                req.uri(),
                seen.join("\n")
            )))
        };
        r.headers_mut()
            .insert(header::ETAG, HeaderValue::from_static(ETAG));
        r.headers_mut()
            .insert("x-upstream", HeaderValue::from_static("remnawave"));
        r
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { laravel::axum::serve(listener, app).await.unwrap() });
    Mock { addr, hits }
}

struct Harness {
    mock: Mock,
    source: Arc<FakeSource>,
    gateway: Arc<Gateway>,
    base: String,
    client: reqwest::Client,
}

impl Harness {
    async fn new(env: &[(&str, &str)]) -> Self {
        install_tls_provider();
        let mock = mock_upstream().await;
        let upstream = format!("http://{}", mock.addr);
        let mut map: BTreeMap<&str, &str> = env.iter().copied().collect();
        map.insert("REMNAWAVE_SUBSCRIPTION_URL", &upstream);
        let config = GatewayConfig::from_map(&map).unwrap();
        let clock = Arc::new(SystemClock::default());
        let base = Gateway::assemble(config.clone(), clock.clone(), None, None);
        let source = Arc::new(FakeSource::default());
        let policy = Arc::new(PolicyEngine::new(
            PolicySettings::from_config(&config),
            clock,
            Some(source.clone() as Arc<dyn BlockSource>),
            None,
            Arc::clone(&base.metrics),
        ));
        let gateway = Arc::new(Gateway { policy, ..base });
        gateway.policy.refresh_epoch().await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = app::subscription::router(Arc::clone(&gateway));
        tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Self {
            mock,
            source,
            gateway,
            base: format!("http://{addr}"),
            client,
        }
    }

    fn block(&self, response_override: Option<serde_json::Value>) {
        self.source.blocks.lock().unwrap().insert(
            key(),
            ActiveBlock {
                id: Uuid::new_v4(),
                expires_at: None,
                response_override,
                version: 1,
            },
        );
    }

    /// Remove the block and commit, as the management API does.
    async fn unblock(&self) {
        self.source.blocks.lock().unwrap().remove(&key());
        let e = self.source.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.gateway.policy.committed(e, &[key()]).await;
    }

    fn hits(&self) -> usize {
        self.mock.hits.load(Ordering::SeqCst)
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.base))
    }

    fn device(&self, path: &str) -> reqwest::RequestBuilder {
        self.get(path)
            .header("x-hwid", HWID)
            .header(header::USER_AGENT, "Happ/3.0.0")
    }
}

async fn body(r: reqwest::Response) -> String {
    r.text().await.unwrap()
}

#[tokio::test]
async fn no_hwid_is_proxied_byte_for_byte() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let direct = h
        .client
        .get(format!("http://{}/{SHORT}?x=1", h.mock.addr))
        .send()
        .await
        .unwrap();
    let via = h.get(&format!("/{SHORT}?x=1")).send().await.unwrap();
    assert_eq!(via.status(), direct.status());
    assert_eq!(via.headers()[header::ETAG], direct.headers()[header::ETAG]);
    assert_eq!(via.headers()["x-upstream"], "remnawave");
    let (a, b) = (body(direct).await, body(via).await);
    // Same request seen upstream, apart from the connection's Host header.
    let strip = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("host="))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&a), strip(&b));
    // A conditional request without HWID keeps its validators: the upstream answers 304.
    let r = h
        .get(&format!("/{SHORT}"))
        .header(header::IF_NONE_MATCH, ETAG)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(h.gateway.metrics.requests_passthrough.get(), 2);
    assert_eq!(h.gateway.metrics.requests_subscription.get(), 0);
}

#[tokio::test]
async fn browsers_and_malformed_hwids_pass_through() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", HWID)
        .header(header::USER_AGENT, "Mozilla/5.0 (X11; Linux x86_64)")
        .send()
        .await
        .unwrap();
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", "short")
        .send()
        .await
        .unwrap();
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", HWID)
        .header("X-HWID", HWID)
        .send()
        .await
        .unwrap();
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    assert_eq!(h.hits(), 3);
    assert_eq!(h.gateway.metrics.hwid_malformed.get(), 2);
    assert_eq!(h.gateway.metrics.decisions_block.get(), 0);
}

#[tokio::test]
async fn malformed_hwid_can_be_enforced() {
    let h = Harness::new(&[("MALFORMED_HWID_POLICY", "enforce")]).await;
    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", "short")
        .send()
        .await
        .unwrap();
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    assert_eq!(h.gateway.metrics.hwid_malformed.get(), 1);
    assert_eq!(h.gateway.metrics.decisions_allow.get(), 1);
}

#[tokio::test]
async fn blocked_device_gets_a_placeholder_without_contacting_upstream() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let r = h
        .device(&format!("/{SHORT}"))
        .header(header::IF_NONE_MATCH, ETAG)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["x-device-blocked"], "true");
    assert!(
        r.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    assert!(r.headers().get(header::ETAG).is_none());
    assert!(
        r.headers()["announce"]
            .to_str()
            .unwrap()
            .starts_with("base64:")
    );
    let text = body(r).await;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .unwrap();
    let uris = String::from_utf8(decoded).unwrap();
    assert!(uris.starts_with("vless://00000000-0000-4000-8000-000000000001@blocked.invalid:443"));
    assert_eq!(h.hits(), 0);
    assert_eq!(h.gateway.metrics.decisions_block.get(), 1);
    assert_eq!(h.gateway.metrics.requests_subscription.get(), 1);
}

#[tokio::test]
async fn placeholder_format_follows_suffix_then_user_agent() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let r = h.device(&format!("/{SHORT}/mihomo")).send().await.unwrap();
    assert!(
        r.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/yaml")
    );
    assert!(body(r).await.contains("proxy-groups"));

    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", HWID)
        .header(header::USER_AGENT, "clash-verge/v2.0.0")
        .send()
        .await
        .unwrap();
    assert!(
        r.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/yaml")
    );

    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", HWID)
        .header(header::USER_AGENT, "SFA/1.11.0")
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
    assert!(v["outbounds"].is_array());

    let r = h.device(&format!("/{SHORT}/json")).send().await.unwrap();
    let v: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
    assert!(v.is_array());
    assert_eq!(h.hits(), 0);
}

#[tokio::test]
async fn configured_client_format_rules_come_before_the_built_in_rules() {
    let h = Harness::new(&[(
        "CLIENT_FORMAT_RULES",
        r#"[{"pattern":"^synthetic-client","format":"mihomo"}]"#,
    )])
    .await;
    h.block(None);
    let r = h
        .get(&format!("/{SHORT}"))
        .header("x-hwid", HWID)
        .header(header::USER_AGENT, "Synthetic-Client/1.0")
        .send()
        .await
        .unwrap();
    assert!(
        r.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/yaml")
    );
    // The path suffix still wins over every rule.
    let r = h
        .get(&format!("/{SHORT}/json"))
        .header("x-hwid", HWID)
        .header(header::USER_AGENT, "Synthetic-Client/1.0")
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&body(r).await).unwrap();
    assert!(v.is_array());
    assert_eq!(h.hits(), 0);
}

#[tokio::test]
async fn head_returns_placeholder_headers_without_a_body() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let get = h.device(&format!("/{SHORT}")).send().await.unwrap();
    let get_len = get.headers()[header::CONTENT_LENGTH].clone();
    let r = h
        .client
        .head(format!("{}/{SHORT}", h.base))
        .header("x-hwid", HWID)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["x-device-blocked"], "true");
    assert_eq!(r.headers()[header::CONTENT_LENGTH], get_len);
    assert!(r.bytes().await.unwrap().is_empty());
    assert_eq!(h.hits(), 0);
}

#[tokio::test]
async fn marker_header_can_be_disabled() {
    let h = Harness::new(&[("BLOCKED_MARKER_HEADER", "false")]).await;
    h.block(None);
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("x-device-blocked").is_none());
}

#[tokio::test]
async fn overrides_apply_and_an_invalid_override_falls_back_to_global() {
    let h = Harness::new(&[]).await;
    h.gateway
        .settings
        .install(2, json!({"announce": {"text": "global text"}}))
        .unwrap();
    let global = format!(
        "base64:{}",
        base64::engine::general_purpose::STANDARD.encode("global text")
    );

    h.block(Some(json!({"announce": {"text": "device text"}})));
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(
        r.headers()["announce"],
        format!(
            "base64:{}",
            base64::engine::general_purpose::STANDARD.encode("device text")
        )
        .as_str()
    );

    h.unblock().await;
    h.block(Some(json!({"supportUrl": "ftp://not-allowed.example.com"})));
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["x-device-blocked"], "true");
    assert_eq!(r.headers()["announce"], global.as_str());
    assert!(r.headers().get("support-url").is_none());
    assert_eq!(h.hits(), 0);
}

#[tokio::test]
async fn allowed_device_is_proxied_with_validators_removed() {
    let h = Harness::new(&[]).await;
    let r = h
        .device(&format!("/{SHORT}?q=1"))
        .header(header::IF_NONE_MATCH, ETAG)
        .header(header::IF_MODIFIED_SINCE, "Thu, 01 Jan 2026 00:00:00 GMT")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let text = body(r).await;
    assert!(text.starts_with(UPSTREAM_BODY), "{text}");
    assert!(text.contains(&format!("uri=/{SHORT}?q=1")), "{text}");
    assert!(text.contains(&format!("x-hwid={HWID}")), "{text}");
    assert!(!text.contains("if-modified-since"), "{text}");
    assert_eq!(h.gateway.metrics.decisions_allow.get(), 1);
    assert_eq!(h.gateway.metrics.upstream_responses.get(), 1);
    assert_eq!(h.gateway.metrics.upstream_seconds.count(), 1);
    assert_eq!(h.gateway.metrics.policy_lookup_seconds.count(), 1);
}

#[tokio::test]
async fn unblock_then_refresh_restores_the_upstream_body() {
    let h = Harness::new(&[]).await;
    h.block(None);
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.headers()["x-device-blocked"], "true");
    h.unblock().await;
    let r = h
        .device(&format!("/{SHORT}"))
        .header(header::IF_NONE_MATCH, ETAG)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.headers().get("x-device-blocked").is_none());
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    assert_eq!(h.hits(), 1);
}

#[tokio::test]
async fn unknown_decision_is_proxied_when_fail_open() {
    let h = Harness::new(&[]).await;
    h.block(None);
    h.source.down.store(true, Ordering::SeqCst);
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    assert_eq!(h.gateway.metrics.decisions_unknown.get(), 1);
    assert_eq!(h.gateway.metrics.fail_open.get(), 1);
}

#[tokio::test]
async fn unknown_decision_is_refused_when_fail_closed_and_never_cached() {
    let h = Harness::new(&[("FAIL_OPEN_ENABLED", "false")]).await;
    h.source.down.store(true, Ordering::SeqCst);
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(r.headers()[header::RETRY_AFTER], "30");
    assert_eq!(h.hits(), 0);
    assert_eq!(h.gateway.metrics.fail_closed.get(), 1);
    // No-HWID requests still pass through while storage is down.
    let r = h.get(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Storage recovers: the outage was not cached.
    h.source.down.store(false, Ordering::SeqCst);
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
}

#[tokio::test]
async fn path_prefix_is_respected() {
    let h = Harness::new(&[("SUBSCRIPTION_PATH_PREFIX", "/sub/")]).await;
    h.block(None);
    let r = h.device(&format!("/sub/{SHORT}")).send().await.unwrap();
    assert_eq!(r.headers()["x-device-blocked"], "true");
    let r = h.device(&format!("/{SHORT}")).send().await.unwrap();
    assert!(body(r).await.starts_with(UPSTREAM_BODY));
    assert_eq!(h.hits(), 1);
}

#[tokio::test]
async fn assets_other_paths_and_management_paths_are_proxied() {
    let h = Harness::new(&[]).await;
    h.block(None);
    for path in [
        "/assets/app.js".to_owned(),
        format!("/{SHORT}/info"),
        "/api/v1/devices/block".to_owned(),
        "/healthz".to_owned(),
        "/metrics".to_owned(),
    ] {
        let r = h.device(&path).send().await.unwrap();
        let text = body(r).await;
        assert!(text.contains(&format!("uri={path}")), "{path}: {text}");
    }
    let r = h
        .client
        .post(format!("{}/api/v1/devices/block", h.base))
        .header(header::AUTHORIZATION, "Bearer synthetic")
        .header(header::CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    let text = body(r).await;
    assert!(text.contains("method=POST"), "{text}");
    assert_eq!(h.hits(), 6);
    // `/healthz` and `/metrics` look like short IDs, so they are evaluated (allowed) and proxied,
    // exactly as Remnawave would route them; they are never answered by the gateway itself.
    assert_eq!(h.gateway.metrics.requests_passthrough.get(), 4);
    assert_eq!(h.gateway.metrics.decisions_allow.get(), 2);
}

#[tokio::test]
async fn upstream_down_maps_to_bad_gateway() {
    install_tls_provider();
    let h = Harness::new(&[]).await;
    // A gateway whose upstream refuses connections.
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);
    let mut map = BTreeMap::new();
    let url = format!("http://{dead_addr}");
    map.insert("REMNAWAVE_SUBSCRIPTION_URL", url.as_str());
    let gw = Arc::new(Gateway::assemble(
        GatewayConfig::from_map(&map).unwrap(),
        Arc::new(SystemClock::default()),
        None,
        None,
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app::subscription::router(Arc::clone(&gw));
    tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });
    let r = h
        .client
        .get(format!("http://{addr}/{SHORT}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(gw.metrics.upstream_errors.get(), 1);
    assert_eq!(gw.metrics.upstream_seconds.count(), 1);
}

#[tokio::test]
async fn placeholders_are_rendered_once_per_identity() {
    install_tls_provider();
    let h = Harness::new(&[]).await;
    let state = Arc::new(app::subscription::Subscription::new(Arc::clone(&h.gateway)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app::subscription::router_with(Arc::clone(&state));
    tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });
    h.block(None);
    for _ in 0..3 {
        h.client
            .get(format!("http://{addr}/{SHORT}"))
            .header("x-hwid", HWID)
            .send()
            .await
            .unwrap();
    }
    assert_eq!(state.render_cache_entries().await, 1);
    h.client
        .get(format!("http://{addr}/{SHORT}/mihomo"))
        .header("x-hwid", HWID)
        .send()
        .await
        .unwrap();
    assert_eq!(state.render_cache_entries().await, 2);
}

#[tokio::test]
async fn serve_stops_on_shutdown_within_grace() {
    install_tls_provider();
    let h = Harness::new(&[]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(app::subscription::serve(
        listener,
        app::subscription::router(Arc::clone(&h.gateway)),
        async move {
            let _ = rx.await;
        },
        Duration::from_millis(200),
    ));
    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("stops")
        .unwrap()
        .unwrap();
}
