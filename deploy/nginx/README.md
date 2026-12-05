# Nginx configs

Both files are complete replacements for a host-network Nginx `conf.d/default.conf` (sanitized: `example.com`, placeholder gate values). Merge only the `upstream subscription_gateway`, `upstream gateway_management`, `limit_req_zone`, the `sub.*` location and the `gateway-api.*` server into your own config if yours differs. Keep your panel, OAuth and cookie-gate blocks unchanged.

## Which one

| | `fail-open.conf` | `fail-closed.conf` |
|---|---|---|
| Gateway down (connect error or timeout) | Retried once on the backup upstream, the real Subscription Page | Nginx returns 502/504 |
| Blocks during a gateway outage | Not enforced (users stay connected) | Enforced (users cut off) |
| Pick when | Availability matters more than blocking | Blocking must never be bypassed |

## Rules that apply to both

- **Nginx fallback is independent of `FAIL_OPEN_ENABLED`.** That variable only controls what the *gateway* does when its storage cannot answer. Whether Nginx bypasses the gateway when the gateway process itself is unreachable is decided only by which file you use. Fail-open Nginx intentionally bypasses custom blocks during a gateway outage. Choose a consistent pair (for example `FAIL_OPEN_ENABLED=true` with `fail-open.conf`).
- **No retry of intentional responses.** Retries are limited to `error timeout` (connection failure or timeout before any response is sent). `http_503`, `http_500` and friends are deliberately not listed, so a blocked response or a fail-closed 503 from the gateway reaches the client unchanged. Do not add `http_*` conditions. `proxy_intercept_errors off` keeps gateway status codes and bodies intact.
- **Failover delay.** With `max_fails=1 fail_timeout=5s` and `proxy_connect_timeout 1s`, the first request after a crash can wait about 1 s before moving to the backup, then the gateway is skipped for 5 s. A hung (accepting but not answering) gateway costs up to `proxy_read_timeout` (15 s) for that request.
- **No management fallback.** `gateway-api.*` has no backup upstream, no retry, and only proxies `/api/v1/`. Health and metrics endpoints (`/healthz`, `/readyz`, `/metrics`) are not exposed through Nginx. Management is always fail-closed.
- **Logs.** `subscription_safe` records no path or query (subscription tokens live there). Nginx error logs can still contain the URI: restrict access and retention.

## The old `intercept_errors ... 444` is dropped

The existing Subscription Page server used `proxy_intercept_errors on; error_page 400 404 500 502 -> 444`, which silently closes the connection on those statuses. That behavior is not applied to the gateway upstream on purpose:

- Subscription clients rely on the gateway's real status codes and bodies (blocked, rate limited, 503 when fail-closed). Converting them to a dropped connection looks like a network error and can hide a block from the user or trigger client retry loops.
- A 502 or 404 from the gateway or from Remnawave through it would otherwise be indistinguishable from a probe rejection and would make outage diagnosis harder.

If you still want to hide errors from scanners, do it at the edge for unknown hosts only (the `ssl_reject_handshake` default server already does this), not on the gateway's responses. The panel server keeps its own `444` gate unchanged.

## Optional hardening

- `gateway-api.*`: uncomment the `allow ...; deny all;` line to restrict management to known IPs. With Cloudflare, DNS-only (grey cloud) is the simplest way to keep IP allowlists accurate. If proxied, configure `set_real_ip_from` with validated Cloudflare ranges and protect the origin.
- Do not trust client-supplied `X-Forwarded-*`: the configs overwrite them with `$remote_addr`.

Validate with `scripts/validate-deploy.sh` (`nginx -t` in a `nginx:1.30` container with throwaway certificates).
