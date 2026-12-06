# Quickstart

Installs from the release bundle: no Rust toolchain and no source checkout needed. Only Docker with Compose is required.

!!! warning
    No stable release has been published yet. Until the first `v*.*.*` release exists there is no bundle to download; the files are `deploy/docker-compose.yml`, `deploy/.env.example` and `deploy/nginx/` in the repository, and the images are development builds (`:dev`, `:sha-<short sha>`).

## 1-3. Install and start

Downloading the release bundle, configuring `.env` and running `docker compose up -d` are described on one page: [Install with Docker Compose](install/docker-compose.md). Every variable is described in [Environment](configure/environment.md).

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
