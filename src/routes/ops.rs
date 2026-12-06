//! Operational routes on the management listener, outside `/api/v1`: liveness, readiness and
//! Prometheus metrics. They are only reachable on the loopback-published management port (the
//! Nginx examples proxy `/api/v1/` only) and never expose secrets or identifiers.

use std::sync::atomic::Ordering;

use laravel::prelude::*;
use serde::Serialize;

use crate::policy::breaker::BreakerState;
use crate::services::gateway::Gateway;

pub fn routes(route: &mut Router) {
    route.get("/healthz", healthz);
    route.get("/readyz", readyz);
    route.get("/metrics", metrics);
}

/// Liveness: the process is up and the management listener answers.
pub async fn healthz() -> Response {
    "ok".with_header("cache-control", "no-store")
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readiness {
    pub ready: bool,
    pub subscription_listener: bool,
    pub upstream_configured: bool,
    pub schema_ready: bool,
    pub settings_loaded: bool,
    pub epoch_authoritative: bool,
    pub management_ready: bool,
    pub fail_open: bool,
    pub database_configured: bool,
    pub cache_configured: bool,
    pub db_circuit: &'static str,
    pub cache_circuit: &'static str,
}

fn breaker(state: BreakerState) -> &'static str {
    match state {
        BreakerState::Closed => "closed",
        BreakerState::Open => "open",
        BreakerState::HalfOpen => "half-open",
    }
}

impl Readiness {
    pub fn of(gw: &Gateway) -> Self {
        let r = &gw.readiness;
        let now = gw.clock.mono();
        let listening = r.subscription_listening.load(Ordering::Acquire);
        // The upstream URL is validated configuration with a default, so it is always set.
        let upstream_configured = true;
        Self {
            ready: listening && upstream_configured,
            subscription_listener: listening,
            upstream_configured,
            schema_ready: r.schema_ready.load(Ordering::Acquire),
            settings_loaded: r.settings_loaded.load(Ordering::Acquire),
            epoch_authoritative: r.epoch_authoritative.load(Ordering::Acquire),
            management_ready: r.management_ready(),
            fail_open: gw.config.fail_open,
            database_configured: gw.pg.is_some(),
            cache_configured: gw.valkey.is_some(),
            db_circuit: breaker(gw.policy.db_breaker.state(now)),
            cache_circuit: breaker(gw.policy.cache_breaker.state(now)),
        }
    }
}

/// Readiness reflects proxy capability, not storage: `200` once the subscription listener
/// serves, even while PostgreSQL or Valkey are down (the flags tell those apart).
pub async fn readyz(gateway: Inject<Gateway>) -> Response {
    let r = Readiness::of(&gateway);
    let status = if r.ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    Json(r)
        .with_status(status)
        .with_header("cache-control", "no-store")
}

fn flag(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

fn breaker_gauge(state: BreakerState) -> f64 {
    match state {
        BreakerState::Closed => 0.0,
        BreakerState::HalfOpen => 0.5,
        BreakerState::Open => 1.0,
    }
}

/// Prometheus text format; `404` when `METRICS_ENABLED=false`.
pub async fn metrics(gateway: Inject<Gateway>) -> Response {
    if !gateway.config.metrics_enabled {
        return "Not Found"
            .with_status(StatusCode::NOT_FOUND)
            .with_header("cache-control", "no-store");
    }
    let r = Readiness::of(&gateway);
    let now = gateway.clock.mono();
    let gauges = [
        (
            "l1_entries",
            "Decisions held in the in-process L1 cache",
            gateway.policy.l1_entry_count() as f64,
        ),
        (
            "subscription_listener_up",
            "1 when the subscription listener is serving",
            flag(r.subscription_listener),
        ),
        (
            "schema_ready",
            "1 when PostgreSQL is reachable and migrated",
            flag(r.schema_ready),
        ),
        (
            "settings_loaded",
            "1 when global settings were loaded from PostgreSQL",
            flag(r.settings_loaded),
        ),
        (
            "epoch_authoritative",
            "1 when the decision epoch was confirmed by PostgreSQL",
            flag(r.epoch_authoritative),
        ),
        (
            "management_ready",
            "1 when the management API is available",
            flag(r.management_ready),
        ),
        (
            "fail_open_enabled",
            "1 when unknown decisions are proxied (FAIL_OPEN_ENABLED=true)",
            flag(r.fail_open),
        ),
        (
            "db_circuit_state",
            "PostgreSQL circuit breaker: 0 closed, 0.5 half-open, 1 open",
            breaker_gauge(gateway.policy.db_breaker.state(now)),
        ),
        (
            "cache_circuit_state",
            "Valkey circuit breaker: 0 closed, 0.5 half-open, 1 open",
            breaker_gauge(gateway.policy.cache_breaker.state(now)),
        ),
    ];
    gateway
        .metrics
        .render(&gauges)
        .with_header("content-type", "text/plain; version=0.0.4; charset=utf-8")
        .with_header("cache-control", "no-store")
}
