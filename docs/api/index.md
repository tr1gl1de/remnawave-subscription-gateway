# Management API

A separate HTTPS listener (default port `3021`, behind Nginx) for managing blocks. Base URL `https://gateway-api.example.com/api/v1`, JSON with camelCase fields, `Authorization: Bearer <token>`. Obtain and rotate tokens as described in [Authentication](authentication.md).

## Endpoints

| Method | Path | Purpose |
|---|---|---|
| POST | `/devices/block` | Idempotent upsert of a block. `201` on create, `200` on update. |
| POST | `/devices/unblock` | Idempotent remove. Repeating returns `200`. |
| POST | `/devices/check` | Authoritative status of one device. |
| GET | `/devices/blocked` | Cursor-paginated list, optional `shortId` filter. |
| POST | `/devices/block/bulk`, `/devices/unblock/bulk` | Bounded atomic batch (proposed maximum 100); all items validated before any change. |
| GET, PATCH | `/settings/blocked-response` | Global placeholder texts and options. |
| POST | `/settings/blocked-response/preview` | Render a candidate without saving. |
| PATCH, DELETE | `/devices/blocked-response` | Update or remove the override of an existing block. |
| GET | `/auth/token` | Token metadata only. |
| POST | `/auth/token/rotate`, `/auth/token/revoke-previous` | Lifecycle, see [Authentication](authentication.md). |
| GET | `/health` | Sanitized management health. |

## Block request

```json
{
  "shortId": "synthetic123",
  "hwid": "synthetic-device-01",
  "reason": "internal only",
  "expiresAt": null,
  "responseOverride": null
}
```

`(shortId, HWID)` is matched exactly, globally across all subscription domains. `expiresAt` is a UTC timestamp or `null` for permanent. `reason` is internal and never shown to the device.

## Errors and retries

Errors use one envelope: `{"error": {"code": "...", "message": "...", "details": {}}}` with statuses `400`, `401`, `403`, `404`, `409`, `422`, `429`, `503`. The envelope never contains secrets. When PostgreSQL is unavailable, reads and writes return `503`, never a false success.

Repeating an identical block or unblock is safe. Conflicting operations on one device may be reordered if retried, so serialize calls per device on the client. Never blind-retry token rotation.

## Placeholder settings

Resolution order: built-in defaults, then global settings, then per-device override. Missing fields inherit; an explicit `null` clears an optional value; arrays replace. Support links default to `null` and only `https` URLs are accepted. The merged result is validated as a whole.

## OpenAPI reference

The complete schema (operation IDs, DTOs, examples, validation) is a **generated artifact**, not hand-written here. Each release attaches `openapi.json`, `openapi.yaml`, a standalone HTML reference and TypeScript definitions in the release bundle; CI publishes the same files per commit. Interactive docs on a running gateway are disabled unless `OPENAPI_UI_ENABLED=true`.
