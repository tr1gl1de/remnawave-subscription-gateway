# Architecture

One Rust process on the official Laravel for Rust framework, with two isolated HTTP listeners sharing one `Gateway` state (policy engine, caches, settings snapshot, storage clients, metrics), as decided in [ADR 0001](../adr/0001-runtime-topology.md):

| Listener | Default port | Built with | Purpose |
|---|---|---|---|
| Subscription | 3020 | Raw Axum router, one fallback handler (`src/subscription/`) | Transparent proxy to the Remnawave subscription page; placeholder for blocked devices. No management routes. |
| Management | 3021 | Laravel application (`Application::serve`) | Authenticated REST API under `/api/v1`, plus `/healthz`, `/readyz`, `/metrics` ([health](../operate/health.md)). |

Nginx terminates TLS and routes domains. PostgreSQL and Valkey are private to the gateway's Compose project; only the upstream subscription page is reached over the Remnawave network.

## Process lifecycle

`src/main.rs` with no arguments (or `serve`):

1. Builds the Laravel application. Invalid environment variables are printed one per line, and the process exits with code 1.
2. Installs logging and starts one Tokio runtime.
3. Resolves the `Gateway` singleton once and binds the subscription listener on `BIND_HOST:SUBSCRIPTION_PORT`. A bind failure exits with code 1.
4. Spawns the background [startup task](../operate/health.md#startup) (`src/services/startup.rs`).
5. Serves the management application on `BIND_HOST:MANAGEMENT_PORT`.

SIGTERM or Ctrl+C stops both listeners. In-flight subscription requests get `SERVER_SHUTDOWN_TIMEOUT` to finish, as management requests do. Any other argument runs a framework console command (`migrate`, `token:*`, `list`). Migrations at startup run that same binary as a child process.

## Hot path

1. Only `GET` and `HEAD` requests are evaluated, and only when all of these hold:
    - The path is a Remnawave subscription path: `[/{SUBSCRIPTION_PATH_PREFIX}]/{shortId}[/{clientType}]`. Segments are percent-decoded and the prefix is matched case-insensitively, as the upstream router does, so encoding the path cannot evade a block.
    - The request carries an `x-hwid` header.
    - The `User-Agent` is not a browser one.

    Everything else is proxied unchanged, including assets, browser pages and `/api/v1/...`, except for a locked subscription (step 5).
2. The HWID value is never normalized. A malformed or repeated `x-hwid` header is counted and, with `MALFORMED_HWID_POLICY=passthrough` (default), proxied without evaluation.
3. The decision for the exact `(shortId, HWID)` comes from the bounded in-memory L1, then Valkey L2, then an indexed PostgreSQL query, all within one lookup deadline. Allow and deny are cached explicitly; misses and errors are not.
4. What happens next depends on the decision:
    - **Blocked:** render the placeholder locally and return `200`; the upstream is not called. The format comes from the path suffix, then User-Agent rules, then Base64. Settings are the global snapshot plus the block's override. An invalid override renders with the global settings, and a render failure renders with built-in defaults, so a confirmed block is never bypassed. `HEAD` gets the same headers with no body. Rendered placeholders are kept in a bounded cache keyed by block id and version, settings version, format and client family; blocks without an override share one entry.
    - **Allowed:** proxy with the conditional request headers (`If-None-Match`, `If-Modified-Since`, …) removed. The upstream then always returns a full body, so a refresh after an unblock replaces the placeholders and never gets a `304`.
    - **Unknown** (storage unavailable): a block already confirmed under the current epoch and still in L1 is enforced even past its TTL; otherwise proxy when `FAIL_OPEN_ENABLED=true`, else return `503` with `Cache-Control: no-store` and `Retry-After: 30`. See the [outage policy](../configure/outage-policy.md). Outages are never cached.
5. A request that is not blocked, and any subscription request that wasn't evaluated (no HWID, a browser), is then checked against the [access policy](../api/index.md#access-policies) of the subscription (`src/policy/access.rs`). Locked policies are held in memory, so this costs one hash lookup and no I/O. The verdict comes from the policy and the clock on every request and is never cached: L1 and L2 only say "no block", so an enrollment window cannot outlive `enrollmentUntil` there. Refused attempts go to a bounded queue that one background task writes to PostgreSQL (`src/attempts.rs`); a full queue drops them, and the response never waits.

Block expiry is checked on every hit and cache TTL is capped to it. Time uses a monotonic clock for durations and UTC for expiry. The hot path logs no paths, queries, HWIDs or tokens; it only counts low-cardinality metrics.

## Consistency

PostgreSQL is authoritative. A mutation commits (with its audit row and a bump of the durable decision epoch) before it is acknowledged; then the touched L1 keys are dropped and the new epoch is written to Valkey. Cache entries are tagged with the epoch observed *before* their lookup started and are trusted only while that epoch is current, so a read racing a write cannot repopulate a stale decision. L2 keys are namespaced by epoch, so a failed Valkey update, a Valkey restart or a stale AOF restore can only surface entries of an epoch the process no longer trusts. The in-process epoch only moves forward once PostgreSQL confirmed it. The startup task re-reads the epoch and the settings every 30 s, which bounds the stale window after a missed update. Access policies follow the same transaction pattern. Each stores the epoch of its commit, so a full reload that races a commit never replaces a newer policy with an older one. The periodic refresh reloads the locked policies only when their number or highest epoch changed. A change is applied in memory before its epoch is trusted, and an allow is written to L2 only for a subscription known to be open. An L2 allow therefore also proves that the subscription was not locked under that epoch, which is what lets those devices through when the gateway restarts during a PostgreSQL outage. Single instance is the supported topology (`src/policy/mod.rs` documents the model).

Response configuration is an atomically swapped snapshot (last valid kept, built-in defaults if none), so a config failure never lets a confirmed block through, and no database query happens per request for it.

## Proxy contract

Method, path, query and relevant headers and body are preserved; hop-by-hop and Connection-nominated headers are stripped; redirects are not followed; the upstream URL is fixed configuration, never derived from the request; bodies are size-limited. Upstream connection failures return `502`, timeouts `504`, oversized bodies `413`, all with `Cache-Control: no-store`.

Architecture decisions are recorded in the [ADR index](../adr/index.md).
