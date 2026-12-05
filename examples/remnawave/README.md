# Remnawave reference examples

Sanitized templates derived from a typical Remnawave topology (host-network Nginx, `remnawave-network` bridge, Subscription Page on 3010). They contain no real domains, IPs or secrets: `example.com`, `203.0.113.x` and `REPLACE_*` placeholders only. They are references, not tested deployments and not a complete Remnawave `.env`.

| Path | What it is |
|---|---|
| `before/` | Remnawave compose, `.env` fragment and Nginx config as they usually look before the gateway |
| `after/remnawave/` | Same Remnawave compose (unchanged) and two Nginx variants: `nginx.fail-open.conf`, `nginx.fail-closed.conf`. Copy one as `nginx.conf` |
| `after/gateway/` | Earlier sketch of the gateway compose and env. The maintained, validated bundle is `deploy/` |

Notes:

- The Remnawave compose is intentionally identical before and after; only Nginx changes.
- Both sample subdomains sit under `example.com`, so a `example.com` + `*.example.com` certificate covers them. Unrelated domains need their own certificate (see `docs/integrate/tls.md`).
- The panel cookie/query gate is illustrative; prefer stronger access control and avoid query credentials.
- Do not run these against production without reading `docs/integrate/remnawave.md`.
