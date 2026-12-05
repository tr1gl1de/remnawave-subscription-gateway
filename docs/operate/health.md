# Health and metrics

| Check | Meaning |
|---|---|
| Management `GET /api/v1/health` | Sanitized management health, no secrets. |
| Subscription listener readiness | Reflects the ability to proxy, not storage alone: the gateway keeps serving when PostgreSQL or Valkey are down. |
| Container health | Use the Compose healthcheck shipped in the release bundle. |

Management endpoints are unavailable until PostgreSQL and the schema are ready; startup retries in bounded background tasks instead of exiting.

## Metrics

Enabled by `METRICS_ENABLED` (default `true`). Metrics are low-cardinality: no shortId, HWID or token ever appears as a label. Families:

- decision outcomes (allow, block, passthrough), cache hit, miss and error per layer
- fail-open and fail-closed activations
- upstream and lookup latency, response status classes
- circuit breaker state per store
- configuration and auth readiness
- malformed HWID count

Alert on sustained fail-open activations or open circuits: they mean blocks are not being enforced (fail-open) or devices are refused (fail-closed). Keep the metrics port off the public internet.
