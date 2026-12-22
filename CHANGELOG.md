# Changelog

All notable changes are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

Migrations: two new tables, applied automatically at start (`AUTO_MIGRATE=true`). With `AUTO_MIGRATE=false` run `gateway migrate --force`: the management API stays unavailable until then.

### Added

- Access policies that lock a subscription to approved devices: other HWIDs, and requests without a usable one, get a placeholder without contacting the upstream, and browsers get a short page. An enrollment window (`enrollmentUntil`) lets new devices in and closes by itself. A device block always wins. Managed with `PUT`, `GET` and `DELETE /api/v1/subscriptions/access-policy`; a client-chosen `revision` protects against stale writes (`409 revision_conflict`). Subscriptions without a policy behave as before.
- Journal of refused connection attempts per locked subscription (`GET` and `DELETE /api/v1/subscriptions/access-attempts`): at most 20 devices, kept for 30 days, written in the background.
- Metrics `gateway_decisions_locked_total`, `gateway_access_attempts_{recorded,dropped,errors}_total` and `gateway_access_load_errors_total`.

### Changed

- With `FAIL_OPEN_ENABLED=false`, a gateway started while PostgreSQL is unreachable answers `503` to subscription requests without an HWID and from browsers too, until it has read the access policies once: it cannot know yet which subscriptions are locked.

### Security

- Updated `serde_json` to 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659). Release 0.1.0 ships 1.0.154. Also updated `serde` to 1.0.230 because 1.0.229 was yanked (DEVLOCK-9).

## [0.1.0] - 2026-12-07

First release. Images: `ghcr.io/tr1gl1de/remnawave-subscription-gateway:0.1.0` (also `0.1`, `latest`), linux/amd64 and linux/arm64. Migrations: the initial schema, applied automatically at start (`AUTO_MIGRATE=true`).

### Added

- Subscription proxy for the Remnawave subscription page on its own listener (default `3020`): transparent forwarding of method, path, query, headers and body; hop-by-hop headers stripped; no redirect following; fixed upstream; body size limit; conditional request headers removed on evaluated refreshes so an unblock never meets a stale `304`.
- Per-device blocks keyed by exact `(shortId, HWID)`, permanent or with `expiresAt`, answered locally with a valid HTTP 200 placeholder in Base64, raw, Xray JSON, Mihomo YAML or sing-box JSON. The format follows the path suffix, then User-Agent rules (built-ins mirror Remnawave's default response rules), then Base64.
- `CLIENT_FORMAT_RULES`: configurable User-Agent format rules, validated strictly at startup.
- Decision engine: bounded in-process L1, Valkey L2 and PostgreSQL, with a durable decision epoch against stale cache repopulation, per-store circuit breakers, a total lookup deadline and `FAIL_OPEN_ENABLED` (default `true`). Known blocks stay enforced during a storage outage, also past the cache TTLs and across a Valkey restart.
- Management API on a separate listener (default `3021`) under `/api/v1`: block, unblock, check, list, bulk operations, per-device placeholder overrides, global placeholder settings with `If-Match` and preview, token metadata, rotation and revocation, authenticated health. Every change is audited and committed in one transaction.
- Token lifecycle: optional `MANAGEMENT_API_TOKEN` bootstrap that never resurrects rotated tokens, `token:create`, `token:status`, `token:rotate`, `token:revoke-previous`, `token:reset` commands; SHA-256 digests, constant-time comparison, grace period for the previous token.
- Startup that serves immediately and brings storage up in the background, with automatic migrations (`AUTO_MIGRATE=true`) and jittered backoff.
- `/healthz`, `/readyz` and Prometheus `/metrics` on the management listener: decision, cache, breaker and fail-open counters, readiness gauges, and latency histograms for policy lookups and the upstream.
- Offline OpenAPI export (`openapi:export`, `scripts/openapi-export.sh`: JSON, YAML, HTML, TypeScript types).
- `install.sh` (ru/en, colored): installs the Compose stack without starting it, autodetects the Remnawave network, Subscription Page and `CUSTOM_SUB_PREFIX`, finds or optionally issues a certificate for the API domain, `--upgrade` (backups, only `GATEWAY_IMAGE` changes, new keys appended), and for the `upstream json` setup switches the Remnawave Nginx after confirmation with a backup first, `nginx -t` with automatic restore and `--rollback-nginx`.
- Documentation in Russian (default) and English, published to GitHub Pages with the OpenAPI reference, mirrored to the GitHub wiki; ready-to-copy `docker-compose.example.yml`.
- Docker image, Compose bundle with PostgreSQL 18.6 and Valkey 9.1.2, Nginx examples for fail-open and fail-closed, end-to-end suite (`scripts/e2e.sh`), k6 benchmark harness (`scripts/bench.sh`), CI, documentation site.

### Not verified

- No VPN client was tested on a real device, and the gateway was not run against a real Remnawave installation; see [Compatibility](docs/compatibility.md) and the [release checklist](docs/operate/release-checklist.md).

[Unreleased]: https://github.com/tr1gl1de/remnawave-subscription-gateway/compare/v0.1.0...dev
[0.1.0]: https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/tag/v0.1.0
