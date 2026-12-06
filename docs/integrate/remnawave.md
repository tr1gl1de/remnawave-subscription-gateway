# Интеграция с Remnawave

Поставьте шлюз между Nginx и Remnawave Subscription Page. URL подписок не меняются. Шлюз работает как отдельный compose-стек и не затрагивает стек Remnawave, его базу данных и его Valkey.

```text
before: client -> Nginx -> Subscription Page :3010
after:  client -> Nginx -> gateway :3020 -> Subscription Page :3010
                   \-> gateway-api.example.com -> gateway :3021 (/api/v1/ only)
```

Допущения: Nginx работает в режиме host network и обращается к портам на loopback (эталонная конфигурация). Если ваш Nginx находится в bridge-сети, подключите его к сети шлюза и используйте DNS-имена Docker вместо `127.0.0.1`. См. [эталонные примеры](https://github.com/tr1gl1de/remnawave-subscription-gateway/tree/dev/examples/remnawave) (`before/` и `after/`). TLS описан в разделе [TLS](tls.md).

Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

## 1. Определите сеть и апстрим

```bash
docker network ls | grep remnawave
docker inspect remnawave-subscription-page --format '{{json .NetworkSettings.Networks}}'
docker port remnawave-subscription-page
```

| Что нужно | Типичное значение |
|---|---|
| `REMNAWAVE_NETWORK` | `remnawave-network` |
| `REMNAWAVE_SUBSCRIPTION_URL` | `http://remnawave-subscription-page:3010` |
| `SUBSCRIPTION_PATH_PREFIX` | как `CUSTOM_SUB_PREFIX` в Remnawave, если он задан |

## 2. Сделайте резервную копию конфигурации Nginx

```bash
cp -a /path/to/remnawave/nginx.conf /path/to/remnawave/nginx.conf.pre-gateway
```

## 3. Скачайте файлы релиза

Скачайте `remnawave-subscription-gateway-<tag>.tar.gz` и `SHA256SUMS` из релиза на GitHub. В архиве лежат `docker-compose.yml`, `.env.example`, `nginx/` (включая `fail-open.conf` и `fail-closed.conf`) и `openapi/`. Rust toolchain и клонирование репозитория не нужны. Пока нет первого стабильного релиза, берите те же файлы из `deploy/` в репозитории.

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
# download the two assets of your chosen version here, then:
sha256sum -c SHA256SUMS
tar -xzf remnawave-subscription-gateway-<tag>.tar.gz --strip-components=1
cp .env.example .env && chmod 600 .env
```

## 4. Сгенерируйте секреты и отредактируйте `.env`

```bash
openssl rand -hex 32   # POSTGRES_PASSWORD
openssl rand -hex 32   # optional MANAGEMENT_API_TOKEN (bootstrap only)
```

Задайте как минимум `GATEWAY_IMAGE` (закрепите версию), `POSTGRES_PASSWORD`, `REMNAWAVE_NETWORK`, `REMNAWAVE_SUBSCRIPTION_URL` и `MANAGEMENT_TRUSTED_HOSTS` (ваш домен API). `DATABASE_URL` выводится compose-файлом из `POSTGRES_PASSWORD`, поэтому пароль хранится в одном месте. Выберите `FAIL_OPEN_ENABLED` (см. [шаг 8](#8-choose-and-apply-the-nginx-config)). Если токена для начальной настройки нет, создайте его после запуска (шаг 6).

## 5. Запустите стек

```bash
cd /opt/subscription-gateway   # каталог шлюза
docker compose config -q && docker compose up -d
docker compose ps
```

Миграции выполняются автоматически в фоне (`AUTO_MIGRATE=true`). Шлюз запускается, даже если PostgreSQL или Valkey ещё не готовы; не добавляйте для него `depends_on`.

## 6. Проверьте состояние

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # proxy ready; JSON shows schemaReady, managementReady
cd /opt/subscription-gateway   # каталог шлюза
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
docker compose exec gateway gateway token:status
```

`/healthz`, `/readyz` и `/metrics` существуют только на порту управления и никогда не публикуются через Nginx. `/readyz` отражает готовность прокси, а не хранилища: состояние хранилища смотрите в полях `schemaReady` и `managementReady`. Пока хранилище недоступно, шлюз отвечает согласно своей политике при сбоях, а API управления отвечает `503`.

## 7. Проверьте локально, прежде чем трогать Nginx

Обратитесь к порту шлюза с реальным URL подписки (или заглушкой), сохранив исходный путь:

```bash
curl -sS -o /dev/null -w '%{http_code}\n' \
  -H 'Host: sub.example.com' http://127.0.0.1:3020/YOUR_SHORT_ID
```

Вы должны получить тот же статус и то же тело, что и через текущий Nginx. Не вставляйте реальные short ID в общие логи.

## 8. Выберите и примените конфигурацию Nginx { #8-choose-and-apply-the-nginx-config }

| Выбор | Файл | Какое значение `FAIL_OPEN_ENABLED` использовать |
|---|---|---|
| Пользователи остаются подключёнными при сбое шлюза | `nginx/fail-open.conf` | `true` |
| Блокировки никогда не обходятся | `nginx/fail-closed.conf` | `false` |

Резервный маршрут Nginx не читает `FAIL_OPEN_ENABLED`; правила (без повтора намеренного 503, без перехвата `444`, без резервного маршрута для управления) описаны в [nginx/README.md](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/deploy/nginx/README.md). Объедините апстримы `subscription_gateway` / `gateway_management` и серверы `sub.*` и `gateway-api.*` со своей конфигурацией, сохранив блоки панели, затем выполните:

```bash
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
```

Управление получает собственное выделенное имя хоста (`gateway-api.example.com`), которое обслуживается сертификатом, покрывающим это имя (см. [TLS](tls.md)). По возможности ограничьте доступ по IP.

## 9. Проверьте блокировку и разблокировку

```bash
API=https://gateway-api.example.com/api/v1
curl -sS -H "Authorization: Bearer $TOKEN" $API/...   # see the API reference for block/unblock calls
```

Заблокируйте тестовое устройство, запросите его подписку (ответ-заглушка, с заголовком-маркером, если он не отключён), разблокируйте устройство и запросите снова. Изменение через API применяется к следующему запросу: коммит сбрасывает кэши этого единственного экземпляра. Если обновление Valkey не удалось, задержку ограничивает обновление эпохи раз в 30 с ([Архитектура](../contribute/architecture.md#consistency)).

## 10. Смоделируйте сбои

| Проверка | Команда | Ожидаемый результат |
|---|---|---|
| Хранилище недоступно | `docker compose stop postgres valkey` | Fail-open: подписки по-прежнему отдаются. Fail-closed: 503. В обоих режимах: блокировки, которые шлюз уже знал, продолжают действовать ([Политика при сбоях](../configure/outage-policy.md)) |
| Шлюз недоступен | `docker compose stop gateway` | Nginx fail-open: отдаётся через резервный маршрут. Nginx fail-closed: 502 |
| Восстановление | `docker compose start postgres valkey gateway` | Нормальная работа после паузы circuit breaker (5 с) |

## 11. Ротация токена

```bash
cd /opt/subscription-gateway   # каталог шлюза
docker compose exec gateway gateway token:rotate
# switch your clients to the new token, then:
docker compose exec gateway gateway token:revoke-previous
```

`token:reset` выдаёт новый токен и аннулирует все остальные; используйте его, если токен утёк. Не логируйте пути запросов и заголовки `Authorization`.

## Обновление

Сначала сделайте резервную копию PostgreSQL, затем выполните pull. Ожидающие миграции выполняются при запуске.

```bash
cd /opt/subscription-gateway   # каталог шлюза
docker compose exec -T postgres pg_dump -U gateway gateway | gzip > gateway-$(date +%F).sql.gz
docker compose pull && docker compose up -d
```

## Откат

Верните изменение в Nginx: старый путь восстановится немедленно; шлюз при этом может продолжать работать.

```bash
cp -a /path/to/remnawave/nginx.conf.pre-gateway /path/to/remnawave/nginx.conf
docker exec remnawave-nginx nginx -t && docker exec remnawave-nginx nginx -s reload
```

Чтобы остановить шлюз, используйте `docker compose stop` (не `down -v`).
