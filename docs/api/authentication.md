# Authentication

One bearer token authorizes the management API. There are no users, roles or scopes. Tokens are 32 random bytes from the OS CSPRNG, shown once, and stored only as a SHA-256 digest; comparison is constant time. At most two tokens are valid at once: current and, during a grace period, previous.

## Bootstrap

Choose one:

1. Set `MANAGEMENT_API_TOKEN` (for example from `openssl rand -hex 32`). It initializes the token state **only if none exists**, transactionally. It never brings back a rotated or revoked token. Remove it from `.env` after the first start.
2. Leave it empty and create a token locally with the CLI: `gateway token create`. Until then management stays disabled.

If the database is lost and restored from an old backup, token state reverts too; a still-set bootstrap variable could re-initialize an empty database. Plan for this when restoring.

## CLI

The CLI works independently of the running server and uses the same transactions.

| Command | Effect |
|---|---|
| `gateway token create` | Create the first token; prints it once. |
| `gateway token status` | Metadata only (no secret). |
| `gateway token rotate --grace-period 3600` | New current token; old one stays valid for the grace period. |
| `gateway token revoke-previous` | End the grace period now. |
| `gateway token reset` | Local admin recovery: immediately revokes everything and issues a new token. Requires explicit confirmation or a non-interactive flag. |

Add `--json` for machine-readable output.

## Rotation over the API

`POST /auth/token/rotate` with `{"gracePeriodSeconds": 3600}` (default `3600`, maximum `86400`, `0` means immediate). The response contains the new token once and the previous token's expiry; it is sent with `no-store` and redacted from logs.

Rules:

- Only the **current** token may rotate or call `revoke-previous`. The previous token still works for normal management calls during the grace period.
- Concurrent rotations are serialized.
- Every request is checked against PostgreSQL, so CLI changes take effect on the next request. Requests already in flight finish under the old authorization.
- With no storage, management fails closed.
- **Never blind-retry rotation.** If the response was lost, the new token is unrecoverable by API; recover locally with `gateway token reset`.

Clients: store the new token and switch to it before the grace period ends.
