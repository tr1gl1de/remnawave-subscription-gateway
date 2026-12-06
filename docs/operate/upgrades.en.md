# Upgrades, backup and rollback

## Upgrade with the script { #upgrade-script }

For an installation made by the [`install.sh` script](../install/docker-compose.md#install-script), upgrade with one command:

```bash
sudo bash install.sh --upgrade            # latest release
sudo bash install.sh --upgrade --version 0.2.0 --dir /opt/subscription-gateway
```

The script downloads the release files with `SHA256SUMS` verification, backs up `docker-compose.yml`, `.env` (mode 600) and `nginx/gateway-api.conf` as `<name>.bak-<UTC time>`, replaces `docker-compose.yml`, changes only `GATEWAY_IMAGE` in `.env`, and appends the keys that exist in the new `.env.example` but are missing in `.env`, with their default values (they are listed in the summary). It **never starts or restarts anything**: at the end it prints the `docker compose pull && docker compose up -d` commands, the `/readyz` check and the rollback commands. All options (`--dry-run`, `--force`, `--channel dev`) are in the [options table](../install/docker-compose.md#install-script). Still back up PostgreSQL before upgrading (step 2 below).

The manual procedure below remains the reference one: it is how installations made without the script are upgraded.

## Upgrade

1. Read the [changelog](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CHANGELOG.md) for breaking changes and migrations.
2. Back up PostgreSQL (the authoritative store, including token state, blocks and settings).
3. Set the new image tag in `GATEWAY_IMAGE` in `.env` (stable semver tags such as `0.1.0`; `dev` and `sha-*` tags are for testing only) and run `docker compose pull && docker compose up -d`.
4. Migrations run on start when `AUTO_MIGRATE=true`; they are idempotent and safe to retry. Verify [health](health.md).

Valkey holds only caches. It runs with AOF (`everysec`) and a volume, but its contents are never trusted over PostgreSQL after a restart; stale entries are discarded by an epoch namespace.

## Backup and restore

Dump PostgreSQL regularly (`pg_dump`). A restore reverts token state and blocks to the backup time: tokens rotated since then are lost, and a still-set `MANAGEMENT_API_TOKEN` can re-initialize an empty database. After a restore, check `gateway token:status` and reset if needed.

## Rollback

Switch the image tag back and restart. Migrations are forward-only; if a release states it contains a non-reversible migration, roll back by restoring the pre-upgrade backup. Rolling back the gateway never affects Remnawave. In the worst case, point Nginx directly at the subscription page to bypass the gateway.
