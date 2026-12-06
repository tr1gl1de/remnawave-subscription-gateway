# Integrate with Remnawave

Put the gateway between Nginx and the Remnawave Subscription Page. Subscription URLs do not change. The gateway runs as its own compose stack and does not touch the Remnawave stack, its database or its Valkey.

```text
before: client -> Nginx -> Subscription Page :3010
after:  client -> Nginx -> gateway :3020 -> Subscription Page :3010
                   \-> gateway-api.example.com -> gateway :3021 (/api/v1/ only)
```

Assumptions: Nginx runs in host network mode and reaches loopback ports (the reference setup). If your Nginx is on a bridge network, attach it to the gateway's network and use Docker DNS names instead of `127.0.0.1`. See the [reference examples](https://github.com/tr1gl1de/remnawave-subscription-gateway/tree/dev/examples/remnawave) (`before/` and `after/`). TLS is covered in [TLS](tls.md).

Never run `docker compose down -v` on an installation with data: it deletes the volumes.

## 1. Discover the network and upstream

```bash
docker network ls | grep remnawave
docker inspect remnawave-subscription-page --format '{{json .NetworkSettings.Networks}}'
docker port remnawave-subscription-page
```

| You need | Typical value |
|---|---|
| `REMNAWAVE_NETWORK` | `remnawave-network` |
| `REMNAWAVE_SUBSCRIPTION_URL` | `http://remnawave-subscription-page:3010` |
| `SUBSCRIPTION_PATH_PREFIX` | same as Remnawave `CUSTOM_SUB_PREFIX`, if set |

## 2. Back up the Nginx config

```bash
cp -a /path/to/remnawave/nginx.conf /path/to/remnawave/nginx.conf.pre-gateway
```

## 3. Download the release assets

Download `remnawave-subscription-gateway-<tag>.tar.gz` and `SHA256SUMS` from the GitHub release. The bundle holds `docker-compose.yml`, `.env.example`, `nginx/` (including `fail-open.conf` and `fail-closed.conf`) and `openapi/`. No Rust toolchain or clone is needed. Until the first stable release exists, take the same files from `deploy/` in the repository.

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
# download the two assets of your chosen version here, then:
sha256sum -c SHA256SUMS
tar -xzf remnawave-subscription-gateway-<tag>.tar.gz --strip-components=1
cp .env.example .env && chmod 600 .env
```

## 4. Generate secrets and edit `.env`

```bash
openssl rand -hex 32   # POSTGRES_PASSWORD
openssl rand -hex 32   # optional MANAGEMENT_API_TOKEN (bootstrap only)
```

Set at least `GATEWAY_IMAGE` (pin a version), `POSTGRES_PASSWORD`, `REMNAWAVE_NETWORK`, `REMNAWAVE_SUBSCRIPTION_URL` and `MANAGEMENT_TRUSTED_HOSTS` (your API domain). `DATABASE_URL` is derived from `POSTGRES_PASSWORD` by the compose file, so the password is stored once. Choose `FAIL_OPEN_ENABLED` (see [step 8](#8-choose-and-apply-the-nginx-config)). Without a bootstrap token, create one after start (step 6).

## 5. Start the stack

```bash
cd /opt/subscription-gateway   # the gateway directory
docker compose config -q && docker compose up -d
docker compose ps
```

Migrations run automatically in the background (`AUTO_MIGRATE=true`). The gateway starts even when PostgreSQL or Valkey are not ready yet; do not add `depends_on` for it.

## 6. Check health

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # proxy ready; JSON shows schemaReady, managementReady
cd /opt/subscription-gateway   # the gateway directory
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
docker compose exec gateway gateway token:status
```

`/healthz`, `/readyz` and `/metrics` exist on the management port only and are never published through Nginx. `/readyz` reflects proxy capability, not storage: check its `schemaReady` and `managementReady` fields for storage. While storage is down the gateway serves according to its outage policy and the management API answers `503`.

## 7. Test locally before touching Nginx

Use a real subscription URL (or a stub) against the gateway port, keeping the original path:

```bash
curl -sS -o /dev/null -w '%{http_code}\n' \
  -H 'Host: sub.example.com' http://127.0.0.1:3020/YOUR_SHORT_ID
```

You should get the same status and body as through the current Nginx. Do not paste real short IDs into shared logs.

## 8. Choose and apply the Nginx config

| Choice | File | `FAIL_OPEN_ENABLED` to pair |
|---|---|---|
| Users stay connected during a gateway outage | `nginx/fail-open.conf` | `true` |
| Blocks are never bypassed | `nginx/fail-closed.conf` | `false` |

Nginx fallback does not read `FAIL_OPEN_ENABLED`; read [nginx/README.md](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/deploy/nginx/README.md) for the rules (no retry of intentional 503, dropped `444` interception, no management fallback). Merge the `subscription_gateway` / `gateway_management` upstreams and the `sub.*` and `gateway-api.*` servers into your config, keeping your panel blocks, then:

```bash
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
```

Management gets its own dedicated hostname (`gateway-api.example.com`), served with a certificate that covers it (see [TLS](tls.md)). Restrict it by IP if possible.

## 9. Verify block and unblock

```bash
API=https://gateway-api.example.com/api/v1
curl -sS -H "Authorization: Bearer $TOKEN" $API/...   # see the API reference for block/unblock calls
```

Block a test device, request its subscription (blocked response, with the marker header unless disabled), unblock it, request again. A change made through the API applies to the next request: the commit invalidates the caches of this single instance. If the Valkey update failed, the 30 s epoch refresh bounds the delay ([Architecture](../contribute/architecture.md#consistency)).

## 10. Simulate outages

| Test | Command | Expect |
|---|---|---|
| Storage down | `docker compose stop postgres valkey` | Fail-open: subscriptions still served. Fail-closed: 503. Both: blocks the gateway already knew stay enforced ([Outage policy](../configure/outage-policy.md)) |
| Gateway down | `docker compose stop gateway` | Nginx fail-open: served via backup. Nginx fail-closed: 502 |
| Recover | `docker compose start postgres valkey gateway` | Normal after the breaker cooldown (5 s) |

## 11. Rotate the token

```bash
cd /opt/subscription-gateway   # the gateway directory
docker compose exec gateway gateway token:rotate
# switch your clients to the new token, then:
docker compose exec gateway gateway token:revoke-previous
```

`token:reset` issues a fresh token and invalidates all others; use it if the token leaked. Do not log request paths or `Authorization` headers.

## Upgrade

Back up PostgreSQL first, then pull. Pending migrations run on start.

```bash
cd /opt/subscription-gateway   # the gateway directory
docker compose exec -T postgres pg_dump -U gateway gateway | gzip > gateway-$(date +%F).sql.gz
docker compose pull && docker compose up -d
```

## Rollback

Revert the Nginx change, which restores the old path immediately; the gateway can stay running.

```bash
cp -a /path/to/remnawave/nginx.conf.pre-gateway /path/to/remnawave/nginx.conf
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
```

To stop the gateway use `docker compose stop` (not `down -v`).
