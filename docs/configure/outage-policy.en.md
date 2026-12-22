# Outage policy

The gateway decides per request whether a device is blocked. When storage is healthy this is a cache lookup (L1, L2, then PostgreSQL). This page covers what happens when that decision cannot be obtained.

## The two modes

| | `FAIL_OPEN_ENABLED=true` (default) | `FAIL_OPEN_ENABLED=false` |
|---|---|---|
| Decision known | Enforced | Enforced |
| Decision unknown (storage down, deadline exceeded, circuit open) | Request is proxied to the real subscription | `503 Service Unavailable` |
| Trade-off | Availability first; blocks are not enforced during the outage | Enforcement first; devices with a valid HWID cannot refresh during the outage |

Rules that hold in both modes:

- A request **without an HWID passes through**, unless the subscription is locked by an [access policy](../api/index.md#access-policies). Native Remnawave rules still apply. The only `503` it can get is described under [Locked subscriptions](#locked-subscriptions).
- A **known block** keeps being enforced during an outage. When no store can answer (error, open circuit breaker or `LOOKUP_DEADLINE_MS` exceeded), a block this process confirmed earlier is still answered with the placeholder, even after `L1_CACHE_TTL_SECONDS` and `L2_CACHE_TTL_SECONDS` have passed and even if Valkey restarted empty. It holds as long as the entry stays in the in-process cache (block entries leave only when `L1_CACHE_MAX_ENTRIES` is reached), until the block's `expiresAt`, and only while no newer decision epoch is known; a gateway restart forgets it. This is safe because blocks cannot be removed while PostgreSQL is down (the management API fails closed). Allows are never served this way: an unknown decision for an allowed device follows the mode above. `gateway_l1_stale_blocks_total` counts these answers.
- An unknown decision is **never cached as allow**; the next request tries again, guarded by the circuit breaker.
- A block the process never looked up before the outage is unknown, unless Valkey still holds it within `L2_CACHE_TTL_SECONDS`.
- Placeholder rendering does not depend on storage: a confirmed block is answered locally even if configuration cannot be refreshed (last valid snapshot, then built-in defaults).
- The management API always fails closed: without PostgreSQL it returns `503`, never a false success.

## Locked subscriptions { #locked-subscriptions }

The process keeps every locked access policy in memory, so a storage outage changes little: refused devices stay refused, an enrollment window closes on time, and subscriptions without a policy are not affected. An approved device still needs a block decision, so when that is unknown the mode above applies.

Policies are read from PostgreSQL at startup. If the gateway starts while PostgreSQL is down, it doesn't know which subscriptions are locked until PostgreSQL answers, and `FAIL_OPEN_ENABLED` decides:

- `true`: requests are proxied, so **locks are not enforced** until then.
- `false`: subscription requests get `503`, including those without an HWID and from browsers. Only a device with an allow in Valkey, which is never stored for a locked subscription, still passes.

Refused attempts are not journaled while PostgreSQL is down.

## Nginx fallback

Nginx handles the case where the gateway process itself is unreachable, independent of `FAIL_OPEN_ENABLED`:

- Fail-open: fall back to the subscription page directly. Blocks and locks are not enforced then.
- Fail-closed: return an error.

Choose the Nginx behavior to match the mode you chose; examples are in [Remnawave integration](../integrate/remnawave.md) and [TLS](../integrate/tls.md). The external proxy must not retry an intentional blocked response or a fail-closed 503 against another upstream.

## Consistency note

PostgreSQL is authoritative. After a block or unblock commits, caches are invalidated, so a refresh reflects it within a bounded window, not necessarily instantly. This is not a claim of immediate global consistency; a single gateway instance is the supported topology.
