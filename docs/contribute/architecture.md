# Architecture

One Rust process on the official Laravel for Rust framework, with two isolated HTTP routers sharing state:

| Listener | Default port | Purpose |
|---|---|---|
| Subscription | 3020 | Transparent proxy to the Remnawave subscription page; placeholder for blocked devices. |
| Management | 3021 | Authenticated REST API, health, OpenAPI. Never reachable through the subscription router. |

Nginx terminates TLS and routes domains. PostgreSQL and Valkey are private to the gateway's Compose project; only the upstream subscription page is reached over the Remnawave network.

## Hot path

1. Recognize a subscription path and format suffix, extract the exact `shortId` and the `x-hwid` header (value is never normalized).
2. No HWID: proxy. Otherwise look up the decision: bounded in-memory L1, then Valkey L2, then an indexed PostgreSQL query. Allow and deny are cached explicitly and separately from misses and errors.
3. Blocked: render the placeholder locally; the upstream is not called. Otherwise proxy.
4. Decision unobtainable: proxy or `503`, per [outage policy](../configure/outage-policy.md). Outages are never cached as allow.

Block expiry is checked on every hit and cache TTL is capped to it. Time uses a monotonic clock for durations and UTC for expiry.

## Consistency

PostgreSQL is authoritative. A mutation commits (with its audit row) before it is acknowledged, then L1 and L2 are invalidated using per-key serialization and version fencing so a concurrent read cannot repopulate a stale value. If Valkey invalidation fails, L2 entries are bypassed until reconciled; an epoch namespace keeps decisions persisted before a restart from being trusted blindly. Single instance is the supported topology.

Response configuration is an atomically swapped snapshot (last valid kept, built-in defaults if none), so a config failure never lets a confirmed block through, and no database query happens per request for it.

## Proxy contract

Method, path, query and relevant headers and body are preserved; hop-by-hop and Connection-nominated headers are stripped; redirects are not followed; the upstream URL is fixed configuration, never derived from the request; bodies are size-limited. Validators are handled so a `304` cannot keep stale nodes after block or unblock.

Architecture decisions are recorded in the [ADR index](../adr/index.md).
