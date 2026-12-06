# Release checklist

For the repository owner. Promoting `dev` to `main`, tagging and publishing a stable release are owner-only steps; no automation or contributor performs them. No stable release exists yet: the first one is planned as `0.1.0` (see the [changelog](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CHANGELOG.md)).

## Images and tags

| Source | Workflow | Image tags | Use |
|---|---|---|---|
| Every push to `dev` | `publish-dev.yml` | `dev`, `sha-<short sha>` | Testing only. Never `latest`, never a version. |
| Tag `vX.Y.Z` on `main` | `release.yml` | `X.Y.Z`, `X.Y`, `latest` | Production; pin `X.Y.Z` in `GATEWAY_IMAGE`. |

Both build `linux/amd64` and `linux/arm64` with SBOM and provenance attestations. `release.yml` refuses a tag whose commit is not on `main`, and creates a **draft** GitHub release with `remnawave-subscription-gateway-vX.Y.Z.tar.gz` (Compose file, `.env.example`, `nginx/`, `openapi/`) and `SHA256SUMS`. The draft is published by hand; publishing it triggers the docs site build (`docs.yml`).

## 1. Before promotion (on `dev`)

- [ ] All CI jobs green on the `dev` head commit: fmt, clippy, tests with PostgreSQL and Valkey, `cargo deny`, docs build with the offline link check, OpenAPI export and lint, Docker build with the Trivy scan, secret scan.
- [ ] Locally, on the same commit: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` (with `GATEWAY_TEST_DATABASE_URL` and `GATEWAY_TEST_REDIS_URL`, see [Contributing](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CONTRIBUTING.md)).
- [ ] `docker build -t rsg:e2e . && scripts/e2e.sh` passes (real PostgreSQL and Valkey, mock upstream, nginx).
- [ ] `scripts/validate-deploy.sh` passes (`docker compose config` and `nginx -t` for both modes).
- [ ] `deploy/docker-compose.example.yml` (the ready-to-copy compose on the [install page](../install/docker-compose.md)) pins the image to `X.Y.Z`: `image: ghcr.io/tr1gl1de/remnawave-subscription-gateway:X.Y.Z`. The `verify` job in `release.yml` refuses the release otherwise.
- [ ] `CHANGELOG.md`: move `[Unreleased]` to `[X.Y.Z] - <date>`; call out migrations and breaking changes.
- [ ] The [compatibility matrix](../compatibility.md) states only what was verified; no row says tested without a recorded run.
- [ ] No real domains, IPs, tokens or credentials in the diff (`example.com`, `203.0.113.0/24` only).

## 2. Promotion and tag (owner)

1. Open a pull request `dev` → `main`, review it, merge it.
2. Tag the merge commit on `main`: `git tag -a vX.Y.Z -m "vX.Y.Z" && git push origin vX.Y.Z`.
3. Wait for `release.yml`: the `verify`, `image` and `bundle` jobs must pass.

## 3. Verify the artifacts

- [ ] `docker pull ghcr.io/<owner>/remnawave-subscription-gateway:X.Y.Z` works for amd64 and arm64.
- [ ] `gh attestation verify oci://ghcr.io/<owner>/remnawave-subscription-gateway:X.Y.Z --owner <owner>` succeeds.
- [ ] Download the draft release's bundle and `SHA256SUMS`; `sha256sum -c SHA256SUMS` passes; the bundle contains `docker-compose.yml`, `.env.example`, `nginx/` and `openapi/`.
- [ ] On a staging host with a normal Docker setup: follow the [quickstart](../quickstart.md) with the bundle, `docker compose up -d`, then `/healthz`, `/readyz` (`managementReady: true`), a block and unblock through the API, and `docker compose stop postgres valkey` to see the chosen outage mode.
- [ ] Publish the draft release, then check that the docs site was rebuilt.

## 4. After the release

- [ ] Upgrade path on staging from the previous version: back up, change `GATEWAY_IMAGE`, `docker compose up -d`, migrations apply automatically ([Upgrades](upgrades.md)).
- [ ] Rollback plan known: previous image tag, or restore the pre-upgrade backup when a release says its migration is not reversible.

## Not tested before 0.1.0

These were **not** verified by the project and should be checked by the owner before relying on them in production:

| Area | Status |
|---|---|
| Real VPN clients (Happ, INCY, OneXray, Mihomo GUIs, Stash, sing-box apps) on devices | NOT TESTED. Only the placeholder files were checked by the cores mihomo 1.19.34, xray 26.11.9 and sing-box 1.14.6 ([Compatibility](../compatibility.md)). |
| A real Remnawave installation and subscription page | NOT TESTED. Remnawave behaviour was read from its source; tests use a mock upstream. |
| TLS with real certificates and Certbot | NOT TESTED. The Nginx examples were checked with `nginx -t` and a self-signed certificate only ([TLS](../integrate/tls.md)). |
| `deploy/docker-compose.yml` on a normal Docker host | NOT TESTED end to end. It is syntax-checked; the end-to-end suite ran the same images with `docker run` in a shared network namespace because bridge networking hangs on the development machine. |
| Release workflow (`release.yml`), multi-arch images, attestations, the bundle | NOT RUN: no tag has been pushed yet. |
| Performance on production hardware | NOT MEASURED. [Benchmarks](benchmarks.md) are one run on a development machine. |
