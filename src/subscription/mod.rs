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

use crate::policy::{Decision, Outcome};
use crate::proxy::{ProxyError, plain};
use crate::render::{ClientFamily, Format, RenderOptions, Rendered, render};
use crate::services::gateway::Gateway;
use crate::settings::builtin_defaults;
pub use request::{Classified, Evaluated, classify};

/// Bound on distinct rendered placeholders kept in memory.
pub const RENDER_CACHE_ENTRIES: u64 = 4_096;

/// `Retry-After` seconds on a fail-closed `503`.
pub const RETRY_AFTER_SECONDS: &str = "30";

/// Identity of a rendered placeholder. Blocks without an override share the global entry.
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
            gw.metrics.requests_passthrough.inc();
            return proxy(gw, req, false).await;
        }
        Classified::Evaluate(e) => e,
    };
    if evaluated.malformed_hwid {
        gw.metrics.hwid_malformed.inc();
    }
    gw.metrics.requests_subscription.inc();

    match gw.policy.decide(&evaluated.key).await {
        Outcome::Decided(Decision::Allow, _) => {
            gw.metrics.decisions_allow.inc();
            proxy(gw, req, true).await
        }
        Outcome::Decided(Decision::Block(block), _) => {
            gw.metrics.decisions_block.inc();
            let format = gw.resolver.resolve(evaluated.format, &evaluated.user_agent);
            let client = ClientFamily::from_user_agent(&evaluated.user_agent);
            let rendered = state
                .placeholder(
                    block.id,
                    block.version,
                    block.response_override.as_ref(),
                    format,
                    client,
                )
                .await;
            placeholder_response(gw, &rendered, req.method() == Method::HEAD)
        }
        Outcome::Unknown(_) => {
            gw.metrics.decisions_unknown.inc();
            if gw.config.fail_open {
                gw.metrics.fail_open.inc();
                proxy(gw, req, true).await
            } else {
                gw.metrics.fail_closed.inc();
                let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable\n");
                r.headers_mut().insert(
                    header::RETRY_AFTER,
                    HeaderValue::from_static(RETRY_AFTER_SECONDS),
                );
                r
            }
        }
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
