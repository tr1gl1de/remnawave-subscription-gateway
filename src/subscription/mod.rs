//! The subscription listener (`SUBSCRIPTION_PORT`): a raw Axum router with one fallback handler.
//!
//! Every request is proxied unchanged to the fixed upstream, except `GET`/`HEAD` requests for a
//! Remnawave subscription path that carry an `x-hwid` header and a non-browser `User-Agent`. Those
//! are evaluated by the policy engine:
//!
//! - **Block:** a placeholder subscription is rendered locally (HTTP 200); the upstream is never
//!   contacted.
//! - **Allow:** proxied with conditional request headers removed, so a refresh after an unblock
//!   always gets the full upstream body rather than a `304` that would keep the placeholders.
//! - **Unknown** (storage unavailable): proxied when `FAIL_OPEN_ENABLED=true`, otherwise `503`
//!   with `Cache-Control: no-store` and `Retry-After`. Unknown decisions are never cached.
//!
//! A subscription locked by an access policy only serves approved HWIDs. Other devices, and requests
//! without a usable HWID, get the placeholder, and browsers get a short page. A device block always
//! wins. Subscriptions that are not locked are not affected.
//!
//! The listener has no management routes: `/api/v1/...` is proxied like any other path. Nothing
//! here logs paths, queries, HWIDs or tokens; outcomes are only counted in low-cardinality metrics.

pub mod request;

use std::future::{Future, IntoFuture as _};
use std::sync::Arc;
use std::time::Duration;

use laravel::axum::Router;
use laravel::axum::body::Body;
use laravel::axum::extract::State;
use laravel::axum::http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode, header};
use laravel::str::Uuid;

use crate::policy::access::{AccessPolicy, AccessVerdict};
use crate::policy::{Decision, Outcome};
use crate::proxy::{ProxyError, plain};
use crate::render::{ClientFamily, Format, RenderOptions, Rendered, render};
use crate::services::gateway::Gateway;
use crate::settings::builtin_defaults;
pub use request::{Anonymous, Classified, Evaluated, anonymous, classify};

/// Bound on distinct rendered placeholders kept in memory.
pub const RENDER_CACHE_ENTRIES: u64 = 4_096;

/// The browser page of a locked subscription.
const LOCK_PAGE: &str = include_str!("lock_page.html");

/// `Retry-After` seconds on a fail-closed `503`.
pub const RETRY_AFTER_SECONDS: &str = "30";

/// Identity of a rendered placeholder, from a block or an access policy. Those without an override share the global entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RenderKey {
    block: Option<(Uuid, i64)>,
    settings_version: i64,
    format: Format,
    client: ClientFamily,
}

/// The subscription listener's state: the shared gateway plus its bounded render cache.
pub struct Subscription {
    gateway: Arc<Gateway>,
    renders: moka::future::Cache<RenderKey, Arc<Rendered>>,
}

impl Subscription {
    pub fn new(gateway: Arc<Gateway>) -> Self {
        Self {
            gateway,
            renders: moka::future::Cache::builder()
                .max_capacity(RENDER_CACHE_ENTRIES)
                .build(),
        }
    }

    /// Rendered placeholders currently cached (for tests and diagnostics).
    pub async fn render_cache_entries(&self) -> u64 {
        self.renders.run_pending_tasks().await;
        self.renders.entry_count()
    }
}

/// The subscription router. Every path goes to the fallback handler.
pub fn router(gateway: Arc<Gateway>) -> Router {
    router_with(Arc::new(Subscription::new(gateway)))
}

pub fn router_with(state: Arc<Subscription>) -> Router {
    Router::new().fallback(handle).with_state(state)
}

/// Serve `router` on `listener` until `shutdown` resolves, then give in-flight requests up to
/// `grace` to finish before returning.
pub async fn serve(
    listener: tokio::net::TcpListener,
    router: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
    grace: Duration,
) -> std::io::Result<()> {
    let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = laravel::axum::serve(listener, router).with_graceful_shutdown(async move {
        shutdown.await;
        let _ = stopping.send(());
    });
    let deadline = async {
        if stopped.await.is_ok() {
            tokio::time::sleep(grace).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        result = server.into_future() => result,
        () = deadline => {
            tracing::warn!("subscription listener stopped with requests still in progress");
            Ok(())
        }
    }
}

async fn handle(State(state): State<Arc<Subscription>>, req: Request<Body>) -> Response<Body> {
    let gw = &state.gateway;
    let classified = classify(&gw.config, req.method(), req.uri().path(), req.headers());
    let evaluated = match classified {
        Classified::Passthrough { malformed_hwid } => {
            if malformed_hwid {
                gw.metrics.hwid_malformed.inc();
            }
            return state.passthrough(req).await;
        }
        Classified::Evaluate(e) => e,
    };
    if evaluated.malformed_hwid {
        gw.metrics.hwid_malformed.inc();
    }
    gw.metrics.requests_subscription.inc();

    let head = req.method() == Method::HEAD;
    let key = &evaluated.key;
    let outcome = gw.policy.decide(key).await;
    // A device block wins over everything an access policy could say.
    if let Outcome::Decided(Decision::Block(block), _) = &outcome {
        gw.metrics.decisions_block.inc();
        return state
            .placeholder_response(
                head,
                (block.id, block.version, block.response_override.as_ref()),
                evaluated.format,
                &evaluated.user_agent,
            )
            .await;
    }
    let hwid = (!evaluated.malformed_hwid).then_some(key.hwid.as_str());
    let allowed = matches!(outcome, Outcome::Decided(..));
    match gw.policy.access(&key.short_id, hwid).await {
        AccessVerdict::Denied(policy) => {
            if hwid.is_some() {
                gw.attempts.record(key, req.headers()).await;
            }
            state
                .locked(head, &policy, evaluated.format, &evaluated.user_agent)
                .await
        }
        AccessVerdict::Open | AccessVerdict::Admitted if allowed => {
            gw.metrics.decisions_allow.inc();
            proxy(gw, req, true).await
        }
        AccessVerdict::Unknown if allowed && gw.policy.vouched_open(key).await => {
            gw.metrics.decisions_allow.inc();
            proxy(gw, req, true).await
        }
        _ => undecided(gw, req, true).await,
    }
}

/// Storage could not decide: apply `FAIL_OPEN_ENABLED`.
async fn undecided(gw: &Gateway, req: Request<Body>, drop_conditionals: bool) -> Response<Body> {
    gw.metrics.decisions_unknown.inc();
    if gw.config.fail_open {
        gw.metrics.fail_open.inc();
        return proxy(gw, req, drop_conditionals).await;
    }
    gw.metrics.fail_closed.inc();
    let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable\n");
    r.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_static(RETRY_AFTER_SECONDS),
    );
    r
}

/// The page a browser gets for a locked subscription. The upstream page is not served: it always
/// embeds the subscription URL, and the connection keys too when the panel enables them.
fn lock_page(gw: &Gateway, head: bool) -> Response<Body> {
    let mut r = Response::new(if head {
        Body::empty()
    } else {
        Body::from(LOCK_PAGE)
    });
    let headers = r.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(LOCK_PAGE.len()));
    if gw.config.blocked_marker_header {
        headers.insert("x-device-blocked", HeaderValue::from_static("true"));
    }
    r
}

impl Subscription {
    /// A request the decision engine doesn't evaluate: proxied unchanged, unless it asks for a
    /// locked subscription. Otherwise leaving out the HWID would get around the lock.
    async fn passthrough(&self, req: Request<Body>) -> Response<Body> {
        let gw = &self.gateway;
        let Some(sub) = anonymous(&gw.config, req.method(), req.uri().path(), req.headers()) else {
            gw.metrics.requests_passthrough.inc();
            return proxy(gw, req, false).await;
        };
        let head = req.method() == Method::HEAD;
        match gw.policy.access(&sub.short_id, None).await {
            AccessVerdict::Denied(_) if sub.browser => {
                gw.metrics.decisions_locked.inc();
                lock_page(gw, head)
            }
            AccessVerdict::Denied(policy) => {
                self.locked(head, &policy, sub.format, &sub.user_agent)
                    .await
            }
            AccessVerdict::Unknown => undecided(gw, req, false).await,
            verdict => {
                gw.metrics.requests_passthrough.inc();
                proxy(gw, req, verdict == AccessVerdict::Admitted).await
            }
        }
    }

    async fn locked(
        &self,
        head: bool,
        policy: &AccessPolicy,
        format: Option<Format>,
        user_agent: &str,
    ) -> Response<Body> {
        self.gateway.metrics.decisions_locked.inc();
        let source = (
            policy.id,
            policy.revision,
            policy.response_override.as_ref(),
        );
        self.placeholder_response(head, source, format, user_agent)
            .await
    }

    /// Answer with the placeholder of a block or a locked subscription: its ID, version and
    /// response override.
    async fn placeholder_response(
        &self,
        head: bool,
        (id, version, response_override): (Uuid, i64, Option<&serde_json::Value>),
        format: Option<Format>,
        user_agent: &str,
    ) -> Response<Body> {
        let gw = &self.gateway;
        let format = gw.resolver.resolve(format, user_agent);
        let client = ClientFamily::from_user_agent(user_agent);
        let rendered = self
            .placeholder(id, version, response_override, format, client)
            .await;
        placeholder_response(gw, &rendered, head)
    }
}

impl Subscription {
    async fn placeholder(
        &self,
        block_id: Uuid,
        block_version: i64,
        response_override: Option<&serde_json::Value>,
        format: Format,
        client: ClientFamily,
    ) -> Arc<Rendered> {
        let key = RenderKey {
            block: response_override.map(|_| (block_id, block_version)),
            settings_version: self.gateway.settings.load().version,
            format,
            client,
        };
        if let Some(hit) = self.renders.get(&key).await {
            return hit;
        }
        let gw = &self.gateway;
        let opts = RenderOptions {
            blocked_marker_header: gw.config.blocked_marker_header,
        };
        // An invalid override resolves to the global settings: never a bypass of the block.
        let (_, settings, override_valid) = gw.settings.effective_for(response_override);
        if !override_valid {
            tracing::warn!("a block's response override is invalid; using the global settings");
        }
        let rendered = match render(&settings, format, client, opts) {
            Ok(r) => r,
            Err(_) => {
                gw.metrics.render_errors.inc();
                tracing::warn!("placeholder render failed; using built-in defaults");
                render(&builtin_defaults(), format, client, opts)
                    .or_else(|_| render(&builtin_defaults(), Format::Base64, client, opts))
                    .expect("built-in defaults render")
            }
        };
        let rendered = Arc::new(rendered);
        self.renders.insert(key, Arc::clone(&rendered)).await;
        rendered
    }
}

fn placeholder_response(gw: &Gateway, rendered: &Rendered, head: bool) -> Response<Body> {
    let body = if head {
        Body::empty()
    } else {
        Body::from(rendered.body.clone())
    };
    let mut r = Response::new(body);
    let headers = r.headers_mut();
    for (name, value) in &rendered.headers {
        match (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            (Ok(n), Ok(v)) => {
                headers.append(n, v);
            }
            _ => gw.metrics.render_errors.inc(),
        }
    }
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(rendered.body.len()),
    );
    r
}

async fn proxy(gw: &Gateway, req: Request<Body>, drop_conditionals: bool) -> Response<Body> {
    let started = std::time::Instant::now();
    let forwarded = gw.upstream.forward(req, drop_conditionals).await;
    gw.metrics.upstream_seconds.observe(started.elapsed());
    match forwarded {
        Ok(r) => {
            gw.metrics.upstream_responses.inc();
            r
        }
        Err(e) => {
            if matches!(e, ProxyError::Timeout | ProxyError::Unavailable) {
                gw.metrics.upstream_errors.inc();
            }
            tracing::warn!(error = %e, "subscription upstream request failed");
            let text = match e {
                ProxyError::BodyTooLarge => "Payload Too Large\n",
                ProxyError::InvalidTarget => "Bad Request\n",
                ProxyError::Timeout => "Gateway Timeout\n",
                ProxyError::Unavailable => "Bad Gateway\n",
            };
            plain(e.status(), text)
        }
    }
}
