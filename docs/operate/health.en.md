# Health and metrics

The operational endpoints live on the **management listener** (`MANAGEMENT_PORT`, default 3021), outside `/api/v1`. The Compose file publishes that port on loopback only and the Nginx examples proxy only `/api/v1/`, so these endpoints are not reachable from the internet. The subscription listener has no health or management routes: every path there is proxied to Remnawave.

| Endpoint | Meaning |
|---|---|
| `GET /healthz` | Liveness: `200 ok` while the process runs. Used by the container `HEALTHCHECK`. |
| `GET /readyz` | Readiness of the **proxy**: `200` once the subscription listener serves, `503` before. Storage outages do not make it fail, because the proxy keeps serving through them; the JSON body says what is degraded. |
| `GET /metrics` | Prometheus text format. `404` when `METRICS_ENABLED=false`. |

When `APP_ENV=production` the management listener answers only these `Host` values: loopback (`127.0.0.1`, `localhost`, `[::1]`, so the container healthcheck works), the host of `APP_URL`, and the hosts in [`MANAGEMENT_TRUSTED_HOSTS`](../configure/environment.md). Any other `Host` gets `400`.

## Readiness body

```json
{
  "ready": true,
  "subscriptionListener": true,
  "upstreamConfigured": true,
  "schemaReady": true,
  "settingsLoaded": true,
  "epochAuthoritative": true,
  "managementReady": true,
  "failOpen": true,
  "databaseConfigured": true,
  "cacheConfigured": true,
  "dbCircuit": "closed",
  "cacheCircuit": "closed"
}
```

| Field | Meaning |
|---|---|
| `schemaReady` | PostgreSQL answered and every gateway table exists. |
| `settingsLoaded` | Global blocked-response settings were read from PostgreSQL. Built-in defaults apply until then. |
| `epochAuthoritative` | The decision-cache epoch was confirmed by PostgreSQL. Until then the Valkey copy is used, if any. |
| `managementReady` | `schemaReady` and `settingsLoaded`: the management API accepts requests. |
| `dbCircuit`, `cacheCircuit` | `closed`, `open` or `half-open`. An open circuit means lookups skip that store. |

The body holds only booleans and fixed words. It never contains URLs, credentials or identifiers.

## Startup

The proxy starts serving immediately, even when PostgreSQL, Valkey or migrations are unavailable. A background task brings storage up behind it and retries with jittered exponential backoff (1 s, doubling up to 30 s). Each attempt:

1. Tries to learn the decision epoch, from Valkey if PostgreSQL is still down, so the L2 cache works during a PostgreSQL outage.
2. Pings PostgreSQL.
3. With `AUTO_MIGRATE=true` (default), runs `gateway migrate --force --no-interaction` as a child process (5-minute timeout) and logs a one-line, sanitized summary.
4. Checks the schema. With `AUTO_MIGRATE=false`, a missing schema is logged with the command to run.
5. Applies the `MANAGEMENT_API_TOKEN` bootstrap (the token itself is never logged), then loads the global settings.
6. Loads the access policies and confirms the decision epoch.

Every 30 s after that, the settings, the access policies and the epoch are refreshed. This recovers from missed updates, such as a change committed while the cache was unreachable. Startup logs say `storage not ready; serving with fallback behaviour` with the attempt number and a sanitized reason. Credentials in connection strings are masked.

Until storage is ready, decisions are unknown, so [`FAIL_OPEN_ENABLED`](../configure/outage-policy.md) decides between proxying and `503`. The same applies to requests without an HWID until the access policies were read once.

## Metrics

Enabled by `METRICS_ENABLED` (default `true`). No shortId, HWID or token ever appears as a label.

| Metric | Type | Meaning |
|---|---|---|
| `gateway_requests_subscription_total` | counter | Subscription requests with an HWID that were evaluated |
| `gateway_requests_passthrough_total` | counter | Requests proxied without evaluation (no HWID, browser, asset, other method) |
| `gateway_hwid_malformed_total` | counter | HWID header present but malformed (or repeated) |
| `gateway_decisions_{allow,block,unknown}_total` | counter | Decision outcomes |
| `gateway_decisions_locked_total` | counter | Requests refused by a locked subscription, browser pages included (see [Access policies](../api/index.md#access-policies)) |
| `gateway_access_attempts_{recorded,dropped,errors}_total` | counter | Refused attempts written to the journal, lost to a full queue, or lost to a PostgreSQL error |
| `gateway_access_load_errors_total` | counter | Failed reads of the access policies; the last known ones stay in use |
| `gateway_fail_open_total`, `gateway_fail_closed_total` | counter | Unknown decisions proxied, or answered with `503` |
| `gateway_l1_{hits,misses}_total`, `gateway_l2_{hits,misses,errors}_total` | counter | Cache layers |
| `gateway_l1_stale_blocks_total` | counter | Known blocks enforced from L1 past their TTL because storage could not answer (see [Outage policy](../configure/outage-policy.md)) |
| `gateway_db_{lookups,errors,circuit_open}_total`, `gateway_lookup_deadline_exceeded_total` | counter | PostgreSQL lookups |
| `gateway_cache_invalidation_failures_total` | counter | Valkey epoch updates that failed after a commit |
| `gateway_upstream_{responses,errors}_total` | counter | Upstream responses, and connection errors or timeouts |
| `gateway_render_errors_total` | counter | Placeholder renders that fell back to built-in defaults |
| `gateway_policy_lookup_seconds` | histogram | Time to obtain a block decision across L1, Valkey and PostgreSQL, unknown outcomes included |
| `gateway_upstream_seconds` | histogram | Time until the upstream answered with response headers, or failed (body streaming excluded) |
| `gateway_l1_entries` | gauge | Decisions in the in-process cache |
| `gateway_subscription_listener_up`, `gateway_schema_ready`, `gateway_settings_loaded`, `gateway_epoch_authoritative`, `gateway_management_ready`, `gateway_fail_open_enabled` | gauge | `1` or `0` |
| `gateway_db_circuit_state`, `gateway_cache_circuit_state` | gauge | `0` closed, `0.5` half-open, `1` open |

Histograms use fixed buckets from 0.5 ms to 10 s (`le` is the only label) plus `_sum` and `_count`. For example, p99 lookup latency: `histogram_quantile(0.99, rate(gateway_policy_lookup_seconds_bucket[5m]))`.

Alert on sustained `gateway_fail_open_total` or `gateway_fail_closed_total` growth, or on an open circuit. They mean blocks are not being enforced (fail-open) or devices are being refused (fail-closed).
