# ADR 0001: Runtime topology

**Status:** Accepted (owner decision 2026-12-06)

## Context

The spec requires one Rust process with two isolated listeners:

- subscription listener on port 3020 (hot path)
- management listener on port 3021

Laravel for Rust 0.2.0 has limits that affect this design:

| Limit | Impact |
|---|---|
| `Application::serve` binds one address (`SERVER_HOST`/`SERVER_PORT`) | Cannot serve two listeners from the framework alone. |
| Built on Axum; `Application::into_router()` exists | A router can be reused in a raw Axum server. |
| `booted` hooks run before the host kind is known (`laravel::foundation::host()` returned `None` in a spike) | Hooks cannot tell `serve` from console commands. |
| Ticks are interval-based | Unsuitable for a server loop. |

## Decision

`src/main.rs` inspects the command line:

- **No arguments, or `serve`:**
  1. Build the Laravel app with `try_create`.
  2. Install logging.
  3. Start one Tokio runtime.
  4. Spawn a lean raw Axum router for the subscription hot path on `SUBSCRIPTION_PORT`.
  5. Serve the Laravel app (management API, health, metrics) with `Application::serve` on `MANAGEMENT_PORT`. `MANAGEMENT_PORT` maps to the framework's `server.port`, and `BIND_HOST` maps to `server.host`.
- **Any other argument:** run `Application::run()`, so framework commands (`migrate`, `token:*`) work unchanged.

Both listeners share one state: policy engine, caches, settings snapshot, and storage clients.

Spike verified on 2026-12-06: both ports answered from one process, and `gateway list` listed the framework commands.

### Migrations

- Migrations are forward-only Laravel migrations.
- With `AUTO_MIGRATE=true` (default), the server runs `gateway migrate --force` as a child process in the background, with retry and backoff.
- Upgrades need only `docker compose pull && docker compose up -d` (owner decision 2026-12-06).
- The subscription proxy serves immediately. The management API returns `503` until the schema is ready.
- The framework has no migration lock, so the MVP runs as a single instance.

## Consequences

| Consequence | Detail |
|---|---|
| Graceful shutdown | The subscription listener must stop on the same signal as the management listener. |
| No Laravel request context on the hot path | Subscription handlers run on raw Axum and do not use Laravel request lifecycle. |
| Single instance | Only one process may run migrations and serve traffic (MVP). |

## Alternatives considered

| Alternative | Outcome |
|---|---|
| Two processes (subscription and management split) | Rejected by owner (2026-12-06). The in-process L1 cache must be invalidated immediately on block or unblock. Splitting requires Valkey pub/sub or PostgreSQL polling and leaves a stale window up to the L1 TTL. |
| Single Laravel `serve` on one address | Rejected. Cannot provide two isolated listeners. |
| Use `booted` hooks to start the listener | Rejected. Hooks run before the host kind is known, so they cannot separate serve from console commands. |
| Use framework ticks for the server loop | Rejected. Tick intervals are not suited to a long-running server loop. |
