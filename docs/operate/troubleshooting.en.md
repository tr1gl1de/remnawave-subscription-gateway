# Troubleshooting

| Symptom | Likely cause | Action |
|---|---|---|
| Gateway exits at start naming a variable | Invalid ENV value | Fix the named variable, see [Environment](../configure/environment.md). |
| Subscriptions work but blocks are not applied | Storage unreachable with `FAIL_OPEN_ENABLED=true` | Check health, circuit metrics and PostgreSQL/Valkey logs. See [Outage policy](../configure/outage-policy.md). |
| `503` on subscription requests | Storage unreachable with `FAIL_OPEN_ENABLED=false`, or upstream down | Check which: fail-closed 503 vs upstream error metrics. |
| Management API `503` | PostgreSQL or schema not ready | Check `/readyz` (`schemaReady`, `managementReady`) and the `storage not ready` log lines; check `DATABASE_URL` and `AUTO_MIGRATE`. See [Health](health.md#startup). |
| Management API `400` through Nginx | `Host` not trusted | Add the API domain to `MANAGEMENT_TRUSTED_HOSTS`. See [Health](health.md). |
| Gateway exits at start naming `CLIENT_FORMAT_RULES` | Invalid rules JSON or pattern | See [Client format rules](../configure/environment.md#client-format-rules). |
| Blocked device gets a placeholder its app cannot parse | Panel uses custom response rules | Mirror them with `CLIENT_FORMAT_RULES`. |
| Management API `401` | Wrong, rotated or expired token | `cd /opt/subscription-gateway && docker compose exec gateway gateway token:status`; after a lost rotation response use `gateway token:reset` the same way. See [Authentication](../api/authentication.md#cli). |
| Blocked device still gets real nodes | Client has not refreshed yet, or sends a different HWID | Blocks apply on next refresh; compare the exact `shortId` and HWID with `POST /devices/check`. |
| Device is not blocked and sends no HWID | By design | Requests without HWID pass through unless the subscription is locked, see [Access policies](../api/index.md#access-policies). |
| A new device gets a placeholder, or a browser gets "Подключение новых устройств выключено" | The subscription is locked | Approve the HWID or open an enrollment window, see [Access policies](../api/index.md#access-policies). |
| Unblocked device still sees the placeholder | Client cached the response | Refresh the subscription in the client; validators are handled so a stale `304` is not served after unblock. |
| External proxy retries the blocked response | Nginx `proxy_next_upstream` too broad | Do not retry intentional blocks or fail-closed 503. See [TLS](../integrate/tls.md). |

Logs never contain raw paths, queries, tokens or HWIDs. When filing an issue use synthetic identifiers and raise detail with `LOG_LEVEL`, for example `info,app=debug`.
