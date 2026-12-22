# Состояние и метрики

Эксплуатационные эндпоинты находятся на **listener управления** (`MANAGEMENT_PORT`, по умолчанию 3021), вне `/api/v1`. Compose-файл публикует этот порт только на loopback, а примеры Nginx проксируют лишь `/api/v1/`, поэтому из интернета эти эндпоинты недоступны. На listener подписок нет маршрутов состояния и управления: каждый путь там проксируется в Remnawave.

| Эндпоинт | Назначение |
|---|---|
| `GET /healthz` | Liveness: `200 ok`, пока процесс работает. Используется контейнерным `HEALTHCHECK`. |
| `GET /readyz` | Готовность **прокси**: `200`, как только listener подписок обслуживает запросы, до этого `503`. Сбои хранилища не приводят к ошибке, потому что прокси продолжает работать и в этих условиях; JSON-тело сообщает, что деградировало. |
| `GET /metrics` | Текстовый формат Prometheus. `404` при `METRICS_ENABLED=false`. |

При `APP_ENV=production` listener управления отвечает только на следующие значения `Host`: loopback (`127.0.0.1`, `localhost`, `[::1]`, чтобы работал healthcheck контейнера), хост из `APP_URL` и хосты из [`MANAGEMENT_TRUSTED_HOSTS`](../configure/environment.md). Любой другой `Host` получает `400`.

## Тело ответа readiness

```json
{
  "ready": true,
  "subscriptionListener": true,
  "upstreamConfigured": true,
  "schemaReady": true,
  "settingsLoaded": true,
  "epochAuthoritative": true,
  "managementReady": true,
  "failOpen": true,
  "databaseConfigured": true,
  "cacheConfigured": true,
  "dbCircuit": "closed",
  "cacheCircuit": "closed"
}
```

| Поле | Значение |
|---|---|
| `schemaReady` | PostgreSQL ответила, и все таблицы шлюза существуют. |
| `settingsLoaded` | Глобальные настройки ответа для заблокированных устройств прочитаны из PostgreSQL. До этого действуют встроенные значения по умолчанию. |
| `epochAuthoritative` | Эпоха кэша решений подтверждена PostgreSQL. До этого используется копия из Valkey, если она есть. |
| `managementReady` | `schemaReady` и `settingsLoaded`: API управления принимает запросы. |
| `dbCircuit`, `cacheCircuit` | `closed`, `open` или `half-open`. Разомкнутый circuit breaker означает, что поиск пропускает это хранилище. |

Тело содержит только булевы значения и фиксированные слова. В нём никогда нет URL, учётных данных или идентификаторов.

## Запуск { #startup }

Прокси начинает обслуживать запросы сразу, даже когда PostgreSQL, Valkey или миграции недоступны. Фоновая задача поднимает хранилище позади него и повторяет попытки с экспоненциальной задержкой с джиттером (1 с, удваивается до 30 с). Каждая попытка:

1. Пытается узнать эпоху решений, из Valkey, если PostgreSQL ещё недоступна, так что кэш L2 работает во время сбоя PostgreSQL.
2. Выполняет ping PostgreSQL.
3. При `AUTO_MIGRATE=true` (по умолчанию) запускает `gateway migrate --force --no-interaction` как дочерний процесс (таймаут 5 минут) и пишет в лог однострочную очищенную сводку.
4. Проверяет схему. При `AUTO_MIGRATE=false` отсутствие схемы пишется в лог вместе с командой, которую нужно выполнить.
5. Применяет начальную настройку `MANAGEMENT_API_TOKEN` (сам токен никогда не логируется), затем загружает глобальные настройки.
6. Загружает политики доступа и подтверждает эпоху решений.

Каждые 30 с после этого настройки, политики доступа и эпоха обновляются. Это восстанавливает пропущенные обновления, например изменение, зафиксированное, пока кэш был недоступен. В логах запуска пишется `storage not ready; serving with fallback behaviour` с номером попытки и очищенной причиной. Учётные данные в строках подключения маскируются.

Пока хранилище не готово, решения неизвестны, поэтому между проксированием и `503` выбирает [`FAIL_OPEN_ENABLED`](../configure/outage-policy.md). То же относится к запросам без HWID, пока политики доступа не прочитаны хотя бы раз.

## Метрики

Включаются через `METRICS_ENABLED` (по умолчанию `true`). Ни shortId, ни HWID, ни токен никогда не появляются в метках.

| Метрика | Тип | Значение |
|---|---|---|
| `gateway_requests_subscription_total` | counter | Запросы подписки с HWID, прошедшие оценку |
| `gateway_requests_passthrough_total` | counter | Запросы, проксированные без оценки (нет HWID, браузер, ресурс, другой метод) |
| `gateway_hwid_malformed_total` | counter | Заголовок HWID есть, но некорректен (или повторяется) |
| `gateway_decisions_{allow,block,unknown}_total` | counter | Исходы решений |
| `gateway_decisions_locked_total` | counter | Отказы закрытых подписок, включая страницы для браузера (см. [Политики доступа](../api/index.md#access-policies)) |
| `gateway_access_attempts_{recorded,dropped,errors}_total` | counter | Попытки, записанные в журнал, потерянные из-за переполнения очереди или из-за ошибки PostgreSQL |
| `gateway_access_load_errors_total` | counter | Неудачные чтения политик доступа; продолжают действовать последние известные |
| `gateway_fail_open_total`, `gateway_fail_closed_total` | counter | Неизвестные решения, проксированные или получившие ответ `503` |
| `gateway_l1_{hits,misses}_total`, `gateway_l2_{hits,misses,errors}_total` | counter | Уровни кэша |
| `gateway_l1_stale_blocks_total` | counter | Известные блокировки, применённые из L1 после истечения TTL, потому что хранилище не смогло ответить (см. [Политика при сбоях](../configure/outage-policy.md)) |
| `gateway_db_{lookups,errors,circuit_open}_total`, `gateway_lookup_deadline_exceeded_total` | counter | Поиски в PostgreSQL |
| `gateway_cache_invalidation_failures_total` | counter | Обновления эпохи в Valkey, не удавшиеся после коммита |
| `gateway_upstream_{responses,errors}_total` | counter | Ответы апстрима, а также ошибки соединения или таймауты |
| `gateway_render_errors_total` | counter | Формирования заглушки, откатившиеся к встроенным значениям по умолчанию |
| `gateway_policy_lookup_seconds` | histogram | Время получения решения о блокировке через L1, Valkey и PostgreSQL, включая неизвестные исходы |
| `gateway_upstream_seconds` | histogram | Время до ответа апстрима с заголовками ответа или до сбоя (без потоковой передачи тела) |
| `gateway_l1_entries` | gauge | Решения в кэше процесса |
| `gateway_subscription_listener_up`, `gateway_schema_ready`, `gateway_settings_loaded`, `gateway_epoch_authoritative`, `gateway_management_ready`, `gateway_fail_open_enabled` | gauge | `1` или `0` |
| `gateway_db_circuit_state`, `gateway_cache_circuit_state` | gauge | `0` замкнут, `0.5` полуоткрыт, `1` разомкнут |

Гистограммы используют фиксированные корзины от 0,5 мс до 10 с (`le` — единственная метка) плюс `_sum` и `_count`. Например, задержка поиска p99: `histogram_quantile(0.99, rate(gateway_policy_lookup_seconds_bucket[5m]))`.

Настройте оповещения на устойчивый рост `gateway_fail_open_total` или `gateway_fail_closed_total`, а также на разомкнутый circuit breaker. Это означает, что блокировки не применяются (fail-open) или устройствам отказывают (fail-closed).
