# Management API

A separate HTTPS listener (default port `3021`, behind Nginx) for managing blocks and access policies. Base URL `https://gateway-api.example.com/api/v1`, JSON with camelCase fields, `Authorization: Bearer <token>` on **every** route. Obtain and rotate tokens as described in [Authentication](authentication.md).

## Endpoints

| Method | Path | Success | Purpose |
|---|---|---|---|
| POST | `/devices/block` | `201` created, `200` updated | Idempotent upsert of a block. |
| POST | `/devices/unblock` | `200` | Idempotent remove; `removed: false` when there was no block. |
| POST | `/devices/check` | `200` | Authoritative status from PostgreSQL. |
| GET | `/devices/blocked` | `200` | Cursor-paginated list, optional `shortId` filter. |
| POST | `/devices/block/bulk` | `200` | 1–100 blocks, all validated first, one transaction. |
| POST | `/devices/unblock/bulk` | `200` | 1–100 removals, all validated first, one transaction. |
| PATCH | `/devices/blocked-response` | `200` | Merge into the override of an existing block (`404` without a block). |
| DELETE | `/devices/blocked-response` | `200` | Remove the override of an existing block; identity in the JSON body. |
| PUT | `/subscriptions/access-policy` | `200` | Replace the access policy of a subscription (`409` on a stale `revision`). |
| GET | `/subscriptions/access-policy?shortId=` | `200` | The stored policy (`404` without one). |
| DELETE | `/subscriptions/access-policy` | `200` | Idempotent remove of the policy and its attempts; `shortId` in the JSON body. |
| GET | `/subscriptions/access-attempts?shortId=` | `200` | Devices a locked subscription refused, most recent first. |
| DELETE | `/subscriptions/access-attempts` | `200` | Remove the attempts of one device or of all; identity in the JSON body. |
| GET | `/settings/blocked-response` | `200` | Global layer, effective settings and version (`ETag`). |
| PATCH | `/settings/blocked-response` | `200` | Merge into the global layer; optional `If-Match`. |
| POST | `/settings/blocked-response/preview` | `200` | Render a candidate patch; nothing is saved. |
| GET | `/auth/token` | `200` | Token metadata only. |
| POST | `/auth/token/rotate` | `200` | Current token only; returns the new token once. |
| POST | `/auth/token/revoke-previous` | `200` | Current token only. |
| GET | `/health` | `200` | Sanitized management health (authenticated; the open liveness probe is `/healthz` outside `/api/v1`). |

## Devices

Identity is `{"shortId": "...", "hwid": "..."}`, matched exactly (never normalized), globally across all subscription domains. `shortId`: 1–128 of letters, digits, `-_.~`. `hwid`: Remnawave's format, 10–64 of letters, digits, `=`, `-`.

### Block

```json
{
  "shortId": "synthetic123",
  "hwid": "synthetic-device-01",
  "reason": "internal only",
  "expiresAt": null,
  "responseOverride": null
}
```

- The request describes the whole block: an omitted optional field is stored as `null` (an update clears it).
- `reason`: internal, at most 1000 characters, never shown to the device and never written to the audit log.
- `expiresAt`: RFC 3339 with an offset, must be in the future; stored in UTC with microsecond precision. `null` means permanent.
- `responseOverride`: a sparse settings layer (see [Placeholder settings](#placeholder-settings)), at most 16 KiB, validated merged over the current global settings. An empty object means no override.

Response (also returned by `check` and the override endpoints):

```json
{
  "shortId": "synthetic123",
  "hwid": "synthetic-device-01",
  "blocked": true,
  "id": "6f2c0b8e-0000-4000-8000-000000000001",
  "reason": "internal only",
  "expiresAt": null,
  "responseOverride": null,
  "createdAt": "2026-12-06T10:00:00Z",
  "updatedAt": "2026-12-06T10:00:00Z",
  "version": 1
}
```

`blocked` is whether the block is active now: an expired block is reported with its fields and `blocked: false`, and it no longer blocks. `check` for a device without a block returns only `shortId`, `hwid` and `blocked: false`. `unblock` returns `{"shortId", "hwid", "blocked": false, "removed": true|false}`.

### List

`GET /devices/blocked?limit=50&shortId=synthetic123&cursor=...` returns `{"items": [...], "nextCursor": "..." | null}`. `limit` is 1–100 (default 50). Items are every stored block, expired ones included (`blocked: false`), ordered by creation time and id. The cursor is opaque and stable: pass `nextCursor` back unchanged; blocks added or removed meanwhile never shift a page boundary. An invalid cursor is `400 invalid_cursor`.

### Bulk

`{"items": [ ... ]}` with 1–100 block items (or identities for unblock). Every item is validated before anything changes; one invalid item or a repeated device rejects the whole request with `422` and per-item fields (`items[3].hwid`). The batch then commits in one transaction. Responses: `{"items": [...], "created": n, "updated": n}` and `{"items": [...], "removed": n}`, items in request order.

### Overrides

`PATCH /devices/blocked-response` with `{"shortId", "hwid", "responseOverride": {...}}` merges the patch into the stored override with the merge rules below and validates the result. `DELETE /devices/blocked-response` with `{"shortId", "hwid"}` as JSON body removes it. Both answer `404 block_not_found` when the device has no block (an expired block still counts as stored).

## Access policies { #access-policies }

An access policy locks a subscription: only approved HWIDs get the real nodes. A subscription without a policy, or with `locked: false`, behaves as usual. For each subscription request the first matching rule decides:

1. The device has an active [block](#devices): the block's placeholder. A block wins over everything below.
2. No policy, or `locked: false`: as without this feature.
3. `enrollmentUntil` is in the future (the enrollment window is open): the request passes.
4. The HWID is in `allowedHwids`: the request passes.
5. Otherwise the device gets a placeholder (HTTP 200) with the policy's `responseOverride`, the upstream is not called, and the attempt is journaled.

A locked subscription outside the window also refuses requests **without a usable HWID** (missing, malformed or repeated `x-hwid`) with the same placeholder, but doesn't journal them. Browsers get a short HTML page instead of the subscription page, see [Compatibility](../compatibility.md#remnawave).

`PUT /subscriptions/access-policy` replaces the whole policy:

```json
{
  "shortId": "synthetic123",
  "locked": true,
  "allowedHwids": ["synthetic-device-01"],
  "enrollmentUntil": null,
  "revision": 7,
  "responseOverride": {"announce": {"text": "New devices are turned off"}}
}
```

- `allowedHwids`: at most 200, stored sorted and without repeats.
- `enrollmentUntil`: RFC 3339 with an offset; `null`, omitted or in the past means no window. It ends by itself, without another request.
- `revision`: an integer from 0 that the client increases with every change. Lower than the stored one, or equal with other content, is refused with `409 revision_conflict` and `details.currentRevision`, and nothing changes. An identical request is `200` and changes nothing.
- `responseOverride`: a settings layer as for [blocks](#block). Set at least `announce.text` and `placeholderHosts`: without an override the device sees the global settings, whose built-in text says the device is blocked.

The response, also of `GET`, has the same fields plus `createdAt` and `updatedAt`. `GET` without a policy is `404 policy_not_found`. `DELETE` with `{"shortId"}` returns `{"shortId", "removed": true|false}`; it forgets the revision too, so a delayed older `PUT` would create the policy again.

### Connection attempts

`GET /subscriptions/access-attempts?shortId=synthetic123`:

```json
{"items": [{"hwid": "synthetic-device-02", "deviceModel": "Synthetic Phone", "platform": "Android", "osVersion": "16", "userAgent": "Happ/3.0", "attempts": 3, "firstSeenAt": "2026-12-22T10:00:00Z", "lastSeenAt": "2026-12-22T10:05:00Z"}]}
```

One entry per device, at most 20 per subscription: a new device replaces the one seen longest ago. Entries are deleted 30 days after the last attempt. Repeats of a device count at most once a minute. Everything except the counters is reported by the device; control characters are removed and long values are cut, but treat the text as untrusted. The journal is written in the background and is best effort: attempts are lost while PostgreSQL is down or the queue is full (see [metrics](../operate/health.md)).

`DELETE /subscriptions/access-attempts` with `{"shortId", "hwid"}` removes one device, with `{"shortId"}` all of them, and returns `{"shortId", "removed": n}`. Approving a device in the policy doesn't remove its entry.

## Placeholder settings

Resolution order: built-in defaults, then global settings, then per-device override. Patches and layers are merged like this:

- a missing key inherits;
- `null` on an optional value (`supportUrl`, `announce.url`, `clients.happ.buttonUrl`, ...) clears it; `null` on a required value (`announce.text`, `placeholderHosts`, ...) removes it from the layer so it inherits again;
- objects merge recursively, arrays and scalars replace.

The merged result is validated as a whole: `https` URLs only, no control characters or header injection, 1–10 placeholder hosts of at most 128 characters, announce at most 200 characters. The global layer is at most 32 KiB, an override 16 KiB.

`GET /settings/blocked-response` returns `{"layer", "effective", "version"}` read from PostgreSQL, with `ETag: "<version>"`. Version `0` means nothing was saved yet (built-in defaults).

`PATCH /settings/blocked-response` takes a patch. With `If-Match: "<version>"` (also `W/"3"` or a bare `3`), a version that is no longer current is refused with **`409 version_conflict`** and `details.currentVersion`; nothing changes. The gateway uses `409` rather than `412` so that every API error stays within the documented status set. Without `If-Match` the patch applies to whatever is current. After the commit the new settings are installed for the subscription listener.

`POST /settings/blocked-response/preview` with `{"patch": {...}, "format": "base64" | "raw" | "xray-json" | "mihomo" | "singbox", "client": "happ" | "incy" | "one-xray" | "other"}` (defaults `base64` and `other`) renders the stored global layer plus the patch without saving it. It returns `{"format", "client", "baseVersion", "headers": [{"name", "value"}], "body"}`, the body as text.

## Errors

Every error uses one envelope, with `Cache-Control: no-store`:

```json
{"error": {"code": "validation_failed", "message": "The request is invalid.", "details": {"issues": [{"field": "hwid", "message": "must be 10 to 64 characters: letters, digits, '=', '-'"}]}}}
```

Messages name fields but never echo submitted values, tokens, reasons or storage error texts.

| Status | Codes | When |
|---|---|---|
| `400` | `invalid_json`, `invalid_body`, `invalid_cursor`, `invalid_if_match` | The body isn't a JSON object, or a cursor / `If-Match` can't be read. |
| `401` | `unauthorized` (with `WWW-Authenticate: Bearer`) | No bearer token; an unknown, revoked or expired token; or **no token is configured yet** (management disabled until `token:create` or the bootstrap variable). |
| `403` | `current_token_required` | The previous token (in its grace period) tried to rotate or revoke. |
| `404` | `block_not_found`, `policy_not_found`, `route_not_found` | No block for an override change; no access policy; unknown route. |
| `409` | `version_conflict` | Stale `If-Match` on settings. |
| `409` | `revision_conflict` | Stale or reused `revision` of an access policy. |
| `422` | `validation_failed` | Invalid fields; `details.issues` lists each. |
| `503` | `management_unavailable` | `DATABASE_URL` is unset, or PostgreSQL / the schema / the settings are not ready yet (startup still retrying). |
| `503` | `storage_unavailable` | A PostgreSQL error on an authoritative read or write, including the per-request token check. The result of a write is then unknown; never a false success. |

Checks run in this order: bearer header present (`401`), management ready (`503`), token checked against PostgreSQL (`503` on storage errors, else `401` if not valid). Errors the framework raises around a handler use the same envelope under `/api/v1`, so no response has another shape:

| Status | Code | When |
|---|---|---|
| `404` | `route_not_found` | Unknown route. |
| `405` | `method_not_allowed` | Wrong method for a route; the `Allow` header is kept. |
| `413` | `payload_too_large` | Body over 2 MB (answered before authentication). |
| `503` | `request_timeout` | The request exceeded the 30 s time limit. |

Rate limiting (`429`) is left to Nginx.

## Consistency and retries

Every change commits in one PostgreSQL transaction together with its audit record (operation, SHA-256 digest of the identity, token slot `current`, `previous` or `cli`; never raw reasons or tokens) and a decision-epoch bump, before the response is sent; the in-process cache is invalidated right after the commit. Concurrent changes serialize on the epoch row, so each committed change gets its own, increasing epoch.

Repeating an identical block, unblock or access policy request is safe. Conflicting operations on one device may be reordered if retried, so serialize calls per device on the client. Never blind-retry token rotation.

## OpenAPI reference

Published reference for the `dev` branch: [HTML (Redoc)](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/), [openapi.json](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/openapi.json), [openapi.yaml](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/openapi.yaml), [openapi.d.ts](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/openapi.d.ts). It is rebuilt on every change to `dev` and may be ahead of the latest release; a given version's spec ships in its release bundle.

The complete schema (operation IDs, DTOs, examples, validation) is a **generated artifact**, not hand-written here. It is produced from the route table and the operation declarations in `src/openapi.rs` and contains exactly the routes under `/api/v1`: no `/healthz`, `/readyz` or `/metrics`. Every operation requires the bearer scheme `bearerAuth` and documents the `401` and `503` error envelope; the description of the document covers pagination (`cursor`, `limit` up to 100), retry semantics, `If-Match`/`409` for settings and the `no-store` rotation responses. `DELETE` operations have a JSON request body, which `laravel-openapi` 0.2.0 documents on any method.

Export it without PostgreSQL, Valkey, the upstream or secrets:

```bash
gateway openapi:export --path openapi.json     # or --stdout
./scripts/openapi-export.sh                    # everything below, into dist/openapi/ (git-ignored)
```

The script runs the export with an empty environment, converts it to `openapi.yaml`, lints it with Redocly, builds the standalone `index.html`, generates `openapi.d.ts` with `openapi-typescript` and writes `build-info.json` (commit, application version, API version). It needs Node 20 or newer and the npm registry; the tool versions are pinned in the script. CI runs it in the `openapi` job, uploads `dist/openapi` as an artifact and, on pull requests, fails on breaking changes against the target branch's exported document (oasdiff). Each release attaches the same files in the release bundle.

Interactive docs on a running gateway (`/docs/api`, `/docs/api.json`) are off unless `OPENAPI_UI_ENABLED=true`, and are never served when `APP_ENV=production`. They are registered on the management listener outside `/api/v1`, need no token and are meant for local development behind the loopback-published port; see [Environment](../configure/environment.md).
