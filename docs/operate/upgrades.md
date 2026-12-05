# Upgrades, backup and rollback

## Upgrade

1. Read the [changelog](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CHANGELOG.md) for breaking changes and migrations.
2. Back up PostgreSQL (the authoritative store, including token state, blocks and settings).
3. Pin the new image tag in `docker-compose.yml` (stable semver tags; `dev` and `sha-*` tags are for testing only) and run `docker compose pull && docker compose up -d`.
4. Migrations run on start when `AUTO_MIGRATE=true`; they are idempotent and safe to retry. Verify [health](health.md).

Valkey holds only caches. It runs with AOF (`everysec`) and a volume, but its contents are never trusted over PostgreSQL after a restart; stale entries are discarded by an epoch namespace.

## Backup and restore

Dump PostgreSQL regularly (`pg_dump`). A restore reverts token state and blocks to the backup time: tokens rotated since then are lost, and a still-set `MANAGEMENT_API_TOKEN` can re-initialize an empty database. After a restore, check `gateway token status` and reset if needed.

## Rollback

Switch the image tag back and restart. Migrations are forward-only; if a release states it contains a non-reversible migration, roll back by restoring the pre-upgrade backup. Rolling back the gateway never affects Remnawave. In the worst case, point Nginx directly at the subscription page to bypass the gateway.
