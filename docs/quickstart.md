# Quickstart

Installs from the release bundle: no Rust toolchain and no source checkout needed. Only Docker with Compose is required.

!!! warning
    No stable release has been published yet. Until the first `v*.*.*` release exists there is no bundle to download; the files are `deploy/docker-compose.yml`, `deploy/.env.example` and `deploy/nginx/` in the repository, and the images are development builds (`:dev`, `:sha-<short sha>`).

## 1. Download the bundle

From the latest release, download `remnawave-subscription-gateway-<tag>.tar.gz` and `SHA256SUMS`, then verify and unpack:

```bash
sha256sum -c SHA256SUMS
tar -xzf remnawave-subscription-gateway-<tag>.tar.gz
cd remnawave-subscription-gateway-<tag>
```

The bundle contains `docker-compose.yml`, `.env.example`, `nginx/` examples and the generated OpenAPI files.

## 2. Configure

```bash
cp .env.example .env
openssl rand -hex 32     # use as MANAGEMENT_API_TOKEN, or leave it empty and create a token with the CLI
```

Edit `.env`: set `GATEWAY_IMAGE` to a pinned tag, `POSTGRES_PASSWORD` (there is no default password; Valkey runs without one on the private network), `REMNAWAVE_NETWORK` and `REMNAWAVE_SUBSCRIPTION_URL` if they differ from the defaults, and `MANAGEMENT_TRUSTED_HOSTS` to your API domain. Every variable is described in [Environment](configure/environment.md).

## 3. Start

```bash
docker compose up -d
docker compose ps
```

The gateway listens on loopback only: subscription port `3020`, management port `3021`. PostgreSQL and Valkey stay on a private network. Migrations run automatically (`AUTO_MIGRATE=true`).

## 4. Route traffic

Point your subscription domains in Nginx at port `3020` and expose the management API over HTTPS. See [Remnawave integration](integrate/remnawave.md) and [TLS](integrate/tls.md).

## 5. Block a device

```bash
curl -X POST https://gateway-api.example.com/api/v1/devices/block \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"shortId":"synthetic123","hwid":"synthetic-device-01","reason":"internal only","expiresAt":null}'
```

The device sees the placeholder after its next subscription refresh. See [API](api/index.md).

!!! note
    Remove `MANAGEMENT_API_TOKEN` from `.env` once the gateway has started: it only initializes an empty installation. See [Authentication](api/authentication.md).
