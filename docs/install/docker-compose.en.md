# Install with Docker Compose

The gateway runs as its own Compose stack (gateway, PostgreSQL, Valkey) next to Remnawave and joins the Remnawave network to reach the Subscription Page. Only Docker with Compose is required.

Two ways:

- **[Ready-to-copy `docker-compose.yml`](#ready-compose)**: one file, image already filled in, no `.env`. Copy it, set the password and domain, start it, then [switch the Remnawave Nginx](#remnawave-nginx).
- **[Release files with `.env`](#release-files)**: the release's compose file and `.env`, every setting in `.env`. Easier to upgrade.

## Ready-to-copy `docker-compose.yml` { #ready-compose }

!!! warning
    There is no stable release yet, so the example uses the `:dev` image, for testing only. After the first release this example pins the latest version number.

```yaml
--8<-- "deploy/docker-compose.example.yml"
```

### 1. Save the file and set the password

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
curl -fsSL -o docker-compose.yml \
  https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy/docker-compose.example.yml
# One random password goes into both DATABASE_URL and POSTGRES_PASSWORD:
sed -i "s/CHANGE_ME_DB_PASSWORD/$(openssl rand -hex 32)/g" docker-compose.yml
chmod 600 docker-compose.yml
```

Or copy the file above into `/opt/subscription-gateway/docker-compose.yml` and run the same `sed` command.

### 2. Check the Remnawave values

Lines that depend on your Remnawave installation are marked with a `Remnawave` comment:

| Setting | Value | How to check |
|---|---|---|
| `REMNAWAVE_SUBSCRIPTION_URL` | the Subscription Page container on the Remnawave network, usually `http://remnawave-subscription-page:3010` | `docker ps --format '{{.Names}}' \| grep subscription` |
| `SUBSCRIPTION_PATH_PREFIX` | the same value as `CUSTOM_SUB_PREFIX` in Remnawave's `.env`; empty if unset | `grep CUSTOM_SUB_PREFIX /opt/remnawave/.env` (your installation path) |
| `networks.remnawave-network.name` | the Remnawave Docker network, usually `remnawave-network` | `docker network ls \| grep remnawave` |
| `MANAGEMENT_TRUSTED_HOSTS` | your management API domain instead of `gateway-api.example.com` | — |

`FAIL_OPEN_ENABLED` sets the behaviour when storage is down: `true` proxies to Remnawave, `false` answers `503` (see [Outage policy](../configure/outage-policy.md)). Other variables can be added under `environment:`; see [Environment](../configure/environment.md).

### 3. Start and check

```bash
docker compose config -q && docker compose up -d
docker compose ps
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON: schemaReady, managementReady
docker compose exec gateway gateway token:create   # management API token, shown once
```

Migrations run automatically at start. Never run `docker compose down -v` on an installation with data: it deletes the volumes.

### 4. Switch the Remnawave Nginx to the gateway { #remnawave-nginx }

Remnawave itself (panel, nodes, Subscription Page) does not change, and users keep their subscription URLs. Only Nginx changes: the subscription domain is proxied to the gateway (`127.0.0.1:3020`), with the Subscription Page as the backup server.

Back up the Nginx configuration and replace the subscription upstream:

```nginx
# before
upstream subscription_page { server 127.0.0.1:3010; keepalive 32; }

# after: gateway first, Subscription Page as backup (fail-open mode)
upstream subscription_gateway {
    server 127.0.0.1:3020 max_fails=1 fail_timeout=5s;
    server 127.0.0.1:3010 backup;
    keepalive 32;
}
```

and in the subscription domain's `location`:

```nginx
proxy_pass http://subscription_gateway;    # was: http://subscription_page
proxy_connect_timeout 1s;
proxy_read_timeout 15s;
proxy_next_upstream error timeout;
proxy_next_upstream_tries 2;
proxy_intercept_errors off;
```

Test and apply: `nginx -t && nginx -s reload` (if Nginx runs in a container, run the same through `docker exec <nginx-container>`, for example `docker exec remnawave-nginx nginx -t`).

Full fail-open and fail-closed configurations, a separate management API domain (`gateway-api.example.com` → `127.0.0.1:3021`, `/api/v1/` only), testing before the switch and rollback are in [Remnawave integration](../integrate/remnawave.md); certificates in [TLS](../integrate/tls.md).

## Release files with `.env` { #release-files }

### Prerequisites

- Docker with the Compose plugin.
- A running Remnawave installation whose Docker network you can see in `docker network ls` (by default `remnawave-network`).
- A domain for the management API (for example `gateway-api.example.com`), see [TLS](../integrate/tls.md).

### 1. Download the release files

After the first stable release the release assets are always available under fixed names at `https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/`:

| File | Contents |
|---|---|
| `remnawave-subscription-gateway.tar.gz` | The bundle: `docker-compose.yml`, `.env.example` (with `GATEWAY_IMAGE` already pinned to that release's version), `nginx/` and `openapi/`. |
| `docker-compose.yml` | The Compose file alone. |
| `.env.example` | The environment template alone. |
| `SHA256SUMS` | Checksums of the files above. |

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download
curl -fsSLO "$BASE/remnawave-subscription-gateway.tar.gz"
curl -fsSLO "$BASE/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf remnawave-subscription-gateway.tar.gz --strip-components=1
```

If you only need the two files, download `docker-compose.yml` and `.env.example` the same way instead of the bundle, then run the same `sha256sum` check.

#### Before the first stable release

Take the files from the `dev` branch and use the `dev` image. This is for testing only:

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy
curl -fsSLO "$BASE/docker-compose.yml"
curl -fsSLO "$BASE/.env.example"
```

Then set `GATEWAY_IMAGE=ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev` in `.env`. Never use `dev` or `sha-*` tags in production.

### 2. Configure `.env`

```bash
cp .env.example .env && chmod 600 .env
openssl rand -hex 32     # POSTGRES_PASSWORD
openssl rand -hex 32     # optional MANAGEMENT_API_TOKEN (bootstrap only)
```

Edit `.env`: set `GATEWAY_IMAGE` (a pinned version in production), `POSTGRES_PASSWORD` (there is no default password; Valkey runs without one on the private network), `REMNAWAVE_NETWORK` and `REMNAWAVE_SUBSCRIPTION_URL` if they differ from the defaults, and `MANAGEMENT_TRUSTED_HOSTS` to your API domain. Every variable is described in [Environment](../configure/environment.md).

Check that the Remnawave network exists under the name set in `REMNAWAVE_NETWORK`:

```bash
docker network ls | grep remnawave-network
```

#### `docker-compose.yml`

```yaml
--8<-- "deploy/docker-compose.yml"
```

#### `.env.example`

```bash
--8<-- "deploy/.env.example"
```

### 3. Start

```bash
docker compose config -q && docker compose up -d
docker compose ps
```

The gateway listens on loopback only: subscription port `3020`, management port `3021`. PostgreSQL and Valkey stay on a private network. Migrations run automatically (`AUTO_MIGRATE=true`); the gateway starts even when storage is not ready yet.

Never run `docker compose down -v` on an installation with data: it deletes the volumes.

### 4. Check health and create a token

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON shows schemaReady, managementReady
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
```

See [Health and metrics](../operate/health.md) for the meaning of the readiness fields and [Authentication](../api/authentication.md) for tokens. Remove `MANAGEMENT_API_TOKEN` from `.env` after the first start: it only initializes an empty installation.

### Next steps

- Route traffic through Nginx and expose the management API: [Remnawave integration](../integrate/remnawave.md) and [TLS](../integrate/tls.md).
- Pin a version, upgrade, back up and roll back: [Upgrades](../operate/upgrades.md).
- Block a first device: [Quickstart](../quickstart.md#5-block-a-device).
