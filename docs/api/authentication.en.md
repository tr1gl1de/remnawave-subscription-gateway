# Authentication

One bearer token authorizes the management API. There are no users, roles or scopes. At most two tokens are valid at once: the current one and, during a grace period after a rotation, the previous one. Only SHA-256 digests are stored, comparison is constant time, and plaintext tokens are shown once and never logged.

Generated tokens are `rsgw_` followed by 32 random bytes from the operating system's CSPRNG written as 64 hex characters (69 characters in all; the prefix lets secret scanners recognize them). The bytes come from the framework (`laravel::crypt::Encrypter::generate_key`, which fills exactly 32 bytes from the OS CSPRNG).

## Bootstrap

Choose one:

1. Set `MANAGEMENT_API_TOKEN` (at least 32 visible ASCII characters, for example from `openssl rand -hex 32`). Once the schema is ready, the server stores it **only if no token state exists**, in one transaction. It never brings back a rotated, revoked or reset token: when state exists the variable is ignored and a warning (without the token) is logged. Remove it from `.env` after the first start.
2. Leave it empty and create a token locally with `gateway token:create`. Until a token exists every API request gets `401` (management disabled).

Restoring the database from an old backup restores its token state too, including tokens you have since rotated away. A database that lost its state is re-initialized by a still-set bootstrap variable. Rotate or reset after such a restore.

## CLI

The commands connect to PostgreSQL themselves (`DATABASE_URL`), so they work whether or not the server is running, and they share the server's service and transactions. Changes apply to the server's next request: the server checks every request against PostgreSQL and caches nothing. Each command accepts `--json`; tokens are printed once, to stdout.

| Command | Effect |
|---|---|
| `gateway token:create` | Create the first token. Fails (exit status `1`) when token state already exists. |
| `gateway token:status` | Metadata only: created and updated times, version, whether a previous token is active and when it expires. |
| `gateway token:rotate --grace-period 3600` | New current token; the old one stays valid for the grace period (`0` revokes it now, at most `86400`). Any older previous token is revoked. |
| `gateway token:revoke-previous` | End the grace period now. |
| `gateway token:reset` | Local admin recovery: immediately revokes the current and previous tokens and issues a new one (also creates state when none exists). Asks for confirmation; without a terminal it aborts unless you pass `--force`. |

In Docker the commands run inside the gateway container. Run `docker compose` **from the gateway directory** (where its `docker-compose.yml` lives, `/opt/subscription-gateway` by default), not from the Remnawave directory, otherwise you get `service "gateway" is not running`. Or address the container by name from any directory (see `docker ps`; with an install in `/opt/subscription-gateway` it is `subscription-gateway-gateway-1`):

```bash
cd /opt/subscription-gateway && docker compose exec gateway gateway token:status
# or from any directory:
docker exec -it subscription-gateway-gateway-1 gateway token:status
```

## Rotation over the API

`POST /auth/token/rotate` with `{"gracePeriodSeconds": 3600}` (optional body; default `3600`, maximum `86400`, `0` means immediate). The response is sent with `Cache-Control: no-store`:

```json
{
  "token": "rsgw_<64 hex characters>",
  "gracePeriodSeconds": 3600,
  "createdAt": "2026-12-06T10:00:00Z",
  "updatedAt": "2026-12-06T11:00:00Z",
  "version": 2,
  "hasPrevious": true,
  "previousExpiresAt": "2026-12-06T12:00:00Z"
}
```

`GET /auth/token` returns the same metadata without `token`, plus `callerSlot` (`current` or `previous`). `POST /auth/token/revoke-previous` returns the metadata after revoking.

Rules:

- Only the **current** token may rotate or call `revoke-previous`; the previous token gets `403 current_token_required`. During the grace period the previous token still works for every other call.
- Rotations serialize on the token row (`SELECT … FOR UPDATE`), and the caller's token is checked again inside that transaction. Of several concurrent rotations with the same current token exactly one succeeds; the others then hold the previous token (`403`) or, with grace `0`, a revoked one (`401`).
- Requests already past the token check when a rotation, revoke or reset commits finish under the old authorization; every later request is checked against the new state.
- Without PostgreSQL, management fails closed: `503`, never access. See [Errors](index.md#errors) for the exact statuses.
- **Never blind-retry rotation.** If the response was lost, the new token can't be recovered by API; recover locally with `gateway token:reset`.

Clients: store the new token and switch to it before the grace period ends.
