# Install with Docker Compose

A complete step-by-step installation of the gateway as its own Compose stack: the gateway, PostgreSQL and Valkey. Only Docker with Compose is required; no Rust toolchain and no source checkout. The stack is independent of the Remnawave compose project and only joins its Docker network to reach the Subscription Page.

!!! warning
    No stable release has been published yet. The "latest release" download links below start working after the first `v*.*.*` release. Until then use the files from the `dev` branch (see [Before the first stable release](#before-the-first-stable-release)); the `dev` image is for testing only.

## Prerequisites

- Docker with the Compose plugin.
- A running Remnawave installation whose Docker network you can see in `docker network ls` (by default `remnawave-network`).
- A domain for the management API (for example `gateway-api.example.com`), see [TLS](../integrate/tls.md).

## 1. Download the release files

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

### Before the first stable release

Take the files from the `dev` branch and use the `dev` image. This is for testing only:

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy
curl -fsSLO "$BASE/docker-compose.yml"
curl -fsSLO "$BASE/.env.example"
```

Then set `GATEWAY_IMAGE=ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev` in `.env`. Never use `dev` or `sha-*` tags in production.

## 2. Configure `.env`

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

### `docker-compose.yml`

```yaml
--8<-- "deploy/docker-compose.yml"
```

### `.env.example`

```bash
--8<-- "deploy/.env.example"
```

## 3. Start

```bash
docker compose config -q && docker compose up -d
docker compose ps
```

The gateway listens on loopback only: subscription port `3020`, management port `3021`. PostgreSQL and Valkey stay on a private network. Migrations run automatically (`AUTO_MIGRATE=true`); the gateway starts even when storage is not ready yet.

Never run `docker compose down -v` on an installation with data: it deletes the volumes.

## 4. Check health and create a token

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON shows schemaReady, managementReady
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
```

See [Health and metrics](../operate/health.md) for the meaning of the readiness fields and [Authentication](../api/authentication.md) for tokens. Remove `MANAGEMENT_API_TOKEN` from `.env` after the first start: it only initializes an empty installation.

## Next steps

- Route traffic through Nginx and expose the management API: [Remnawave integration](../integrate/remnawave.md) and [TLS](../integrate/tls.md).
- Pin a version, upgrade, back up and roll back: [Upgrades](../operate/upgrades.md).
- Block a first device: [Quickstart](../quickstart.md#5-block-a-device).
