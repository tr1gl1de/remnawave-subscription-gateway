# Environment variables

Configuration comes only from environment variables (a `.env` file works). An invalid value stops startup with a message naming every offending variable; values are never silently replaced by defaults. Empty means unset.

## Gateway

| Variable | Default | Range / values | Meaning |
|---|---|---|---|
| `FAIL_OPEN_ENABLED` | `true` | `true/false/1/0/yes/no/on/off` | Behavior when a block decision cannot be obtained. See [outage policy](outage-policy.md). |
| `BIND_HOST` | `127.0.0.1` | host/IP | Listen address for both listeners. |
| `SUBSCRIPTION_PORT` | `3020` | 1-65535 | Subscription listener. Must differ from `MANAGEMENT_PORT`. |
| `MANAGEMENT_PORT` | `3021` | 1-65535 | Management API listener. |
| `REMNAWAVE_SUBSCRIPTION_URL` | `http://remnawave-subscription-page:3010` | `http(s)` URL, no credentials, query or fragment | Fixed upstream subscription page. |
| `SUBSCRIPTION_PATH_PREFIX` | unset | letters, digits, `-_.~`, `/` | Path prefix before subscription routes, mirroring Remnawave `CUSTOM_SUB_PREFIX`. |
| `DATABASE_URL` | unset | `postgres://` or `postgresql://` | Authoritative PostgreSQL. Without it management is unavailable. |
| `REDIS_URL` | unset | `redis://`, `rediss://`, `valkey://` | Valkey L2 cache. Without it L1 and PostgreSQL are used. |
| `L1_CACHE_TTL_SECONDS` | `5` | 0-3600 | In-memory decision TTL, capped to block expiry. `0` disables L1, including the outage enforcement of known blocks described in [Outage policy](outage-policy.md). |
| `L1_CACHE_MAX_ENTRIES` | `100000` | 0-10000000 | In-memory cache bound. Allow entries also leave after their TTL; block entries only when the bound is reached. |
| `L2_CACHE_TTL_SECONDS` | `60` | 0-86400 | Valkey decision TTL. |
| `VALKEY_TIMEOUT_MS` | `100` | 1-10000 | Per-call Valkey timeout. |
| `DATABASE_TIMEOUT_MS` | `200` | 1-30000 | PostgreSQL timeout including pool acquisition. |
| `DATABASE_MAX_CONNECTIONS` | `5` | 1-200 | PostgreSQL pool size. |
| `LOOKUP_DEADLINE_MS` | `300` | 1-30000 | Total budget for one decision lookup across all layers. |
| `UPSTREAM_CONNECT_TIMEOUT_MS` | `2000` | 1-60000 | Upstream connect timeout. |
| `UPSTREAM_REQUEST_TIMEOUT_MS` | `10000` | 1-600000 | Upstream total request timeout. |
| `UPSTREAM_MAX_BODY_BYTES` | `1048576` | 1024-67108864 | Request body limit toward upstream. |
| `CIRCUIT_BREAKER_FAILURES` | `5` | 1-1000 | Consecutive failures before a storage circuit opens. |
| `CIRCUIT_BREAKER_COOLDOWN_MS` | `5000` | 1-600000 | Time an open circuit waits before probing. |
| `MANAGEMENT_API_TOKEN` | unset | validated at startup (minimum length enforced) | Bootstrap only: initializes an absent token state, never resurrects a rotated or revoked one. See [authentication](../api/authentication.md). |
| `AUTO_MIGRATE` | `true` | boolean | Apply migrations on startup, retrying in the background if storage is down. |
| `MANAGEMENT_TRUSTED_HOSTS` | empty | comma-separated hosts, `*.` wildcard allowed | Host names the management listener accepts in production besides loopback and `APP_URL`'s host; set it to your API domain or Nginx requests get `400`. |
| `OPENAPI_UI_ENABLED` | `false` | boolean | Serve interactive API docs (`/docs/api`) on the management listener. Ignored when `APP_ENV=production`; see [Management API](../api/index.md#openapi-reference). |
| `METRICS_ENABLED` | `true` | boolean | Expose low-cardinality Prometheus metrics. |
| `MALFORMED_HWID_POLICY` | `passthrough` | `passthrough`, `enforce` | `passthrough` proxies unchanged (Remnawave ignores malformed HWIDs); `enforce` looks up the raw value. A [locked](../api/index.md#access-policies) subscription refuses them with either value. |
| `BLOCKED_MARKER_HEADER` | `true` | boolean | Add a marker header to placeholder responses so Nginx can recognize them. |
| `CLIENT_FORMAT_RULES` | empty | JSON array, at most 64 rules | User-Agent rules for the placeholder format, checked before the built-in ones. See [below](#client-format-rules). |

### Client format rules

A blocked device gets a placeholder in the format its app expects: the path suffix decides first, then User-Agent rules, then Base64 (see [Compatibility](../compatibility.md#format-selection)). The built-in rules mirror Remnawave's default response rules. If your panel uses custom response rules, mirror them with `CLIENT_FORMAT_RULES`, a JSON array of `{"pattern", "format"}` objects:

```bash
CLIENT_FORMAT_RULES='[{"pattern":"^happ","format":"xray-json"},{"pattern":"^v2raytun","format":"raw"}]'
```

- `pattern` is a case-insensitive regular expression tested against the `User-Agent` header; the first matching rule wins.
- `format` is one of `base64`, `raw`, `xray-json`, `mihomo`, `singbox`.
- Invalid JSON, an unknown field or format, an empty or invalid pattern, or more than 64 rules stop startup naming `CLIENT_FORMAT_RULES`.

Texts, support links and per-device overrides of the placeholder are not environment variables: they are managed through the [API](../api/index.md).

## Framework variables

These belong to Laravel for Rust, not to the gateway.

| Variable | Default | Meaning |
|---|---|---|
| `APP_ENV` | `production` | Environment name. Unset means production. |
| `APP_DEBUG` | framework default | Keep `false` in production. |
| `APP_KEY` | not required | The gateway does not use framework encryption or sessions. |
| `SERVER_SHUTDOWN_TIMEOUT` | `20` seconds | Graceful-shutdown wait for in-flight work. Keep it below your container stop grace period. |
| `LOG_LEVEL` | `info` | Filter such as `info,app=debug`. `RUST_LOG` takes precedence when set. |
| `LOG_FORMAT` | `text` | `text` or `json`. |
| `LOG_CHANNEL` | `stderr` | Comma-separated channels, e.g. `stderr,daily`. |

The gateway never logs raw paths, query strings, tokens or HWIDs, at any log level.
