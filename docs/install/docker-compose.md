# Установка через Docker Compose

Шлюз ставится как отдельный Compose-стек (шлюз, PostgreSQL, Valkey) рядом с Remnawave и подключается к сети Remnawave, чтобы ходить в Subscription Page. Нужен только Docker с Compose.

Есть два варианта:

- **[Готовый `docker-compose.yml`](#ready-compose)** — один файл, образ уже подставлен, `.env` не нужен. Скопируйте, замените пароль и домен, запустите, затем [переключите Nginx Remnawave](#remnawave-nginx).
- **[Файлы релиза с `.env`](#release-files)** — compose-файл и `.env` из релиза, все настройки в `.env`. Удобнее для обновлений.

## Готовый `docker-compose.yml` { #ready-compose }

!!! warning "Внимание"
    Стабильных релизов пока нет, поэтому в примере стоит образ `:dev` — только для тестирования. После первого релиза в этом примере будет закреплён номер последней версии.

```yaml
--8<-- "deploy/docker-compose.example.yml"
```

### 1. Сохраните файл и задайте пароль

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
curl -fsSL -o docker-compose.yml \
  https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy/docker-compose.example.yml
# Один и тот же случайный пароль подставится и в DATABASE_URL, и в POSTGRES_PASSWORD:
sed -i "s/CHANGE_ME_DB_PASSWORD/$(openssl rand -hex 32)/g" docker-compose.yml
chmod 600 docker-compose.yml
```

Или просто скопируйте файл выше в `/opt/subscription-gateway/docker-compose.yml` и выполните ту же команду `sed`.

### 2. Сверьте значения Remnawave

В файле строки, которые зависят от вашей установки Remnawave, помечены комментарием `Remnawave`:

| Параметр | Что указать | Как проверить |
|---|---|---|
| `REMNAWAVE_SUBSCRIPTION_URL` | адрес контейнера Subscription Page в сети Remnawave, обычно `http://remnawave-subscription-page:3010` | `docker ps --format '{{.Names}}' \| grep subscription` |
| `SUBSCRIPTION_PATH_PREFIX` | то же значение, что `CUSTOM_SUB_PREFIX` в `.env` Remnawave; пусто, если префикс не задан | `grep CUSTOM_SUB_PREFIX /opt/remnawave/.env` (путь к вашей установке) |
| `networks.remnawave-network.name` | имя Docker-сети Remnawave, обычно `remnawave-network` | `docker network ls \| grep remnawave` |
| `MANAGEMENT_TRUSTED_HOSTS` | ваш домен API управления вместо `gateway-api.example.com` | — |

`FAIL_OPEN_ENABLED` задаёт поведение при недоступном хранилище: `true` — проксировать в Remnawave, `false` — отвечать `503` (см. [Политика при сбоях](../configure/outage-policy.md)). Остальные переменные можно добавить в `environment:`, они описаны в разделе [Переменные окружения](../configure/environment.md).

### 3. Запустите и проверьте

```bash
docker compose config -q && docker compose up -d
docker compose ps
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON: schemaReady, managementReady
docker compose exec gateway gateway token:create   # токен API управления, показывается один раз
```

Миграции выполняются автоматически при старте. Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

### 4. Переключите Nginx Remnawave на шлюз { #remnawave-nginx }

Сам Remnawave (панель, ноды, Subscription Page) не меняется, адреса подписок у пользователей остаются прежними. Меняется только Nginx: домен подписок теперь проксируется в шлюз (`127.0.0.1:3020`), а Subscription Page остаётся запасным сервером.

Сделайте резервную копию конфигурации Nginx и замените upstream подписок:

```nginx
# было
upstream subscription_page { server 127.0.0.1:3010; keepalive 32; }

# стало: шлюз основной, Subscription Page — запасной (режим fail-open)
upstream subscription_gateway {
    server 127.0.0.1:3020 max_fails=1 fail_timeout=5s;
    server 127.0.0.1:3010 backup;
    keepalive 32;
}
```

и в `location` домена подписок:

```nginx
proxy_pass http://subscription_gateway;    # было: http://subscription_page
proxy_connect_timeout 1s;
proxy_read_timeout 15s;
proxy_next_upstream error timeout;
proxy_next_upstream_tries 2;
proxy_intercept_errors off;
```

Проверьте и примените: `nginx -t && nginx -s reload` (если Nginx работает в контейнере, выполните то же через `docker exec <контейнер-nginx>`, например `docker exec remnawave-nginx nginx -t`).

Полные конфигурации для режимов fail-open и fail-closed, отдельный домен для API управления (`gateway-api.example.com` → `127.0.0.1:3021`, только `/api/v1/`), проверка до переключения и откат описаны в разделе [Интеграция с Remnawave](../integrate/remnawave.md); сертификаты — в разделе [TLS](../integrate/tls.md).

## Файлы релиза с `.env` { #release-files }

### Требования

- Docker с плагином Compose.
- Работающая установка Remnawave, Docker-сеть которой видна в `docker network ls` (по умолчанию `remnawave-network`).
- Домен для API управления (например, `gateway-api.example.com`), см. [TLS](../integrate/tls.md).

### 1. Скачайте файлы релиза

После первого стабильного релиза файлы релиза всегда доступны под фиксированными именами по адресу `https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/`:

| Файл | Содержимое |
|---|---|
| `remnawave-subscription-gateway.tar.gz` | Архив: `docker-compose.yml`, `.env.example` (в нём `GATEWAY_IMAGE` уже закреплён на версии этого релиза), `nginx/` и `openapi/`. |
| `docker-compose.yml` | Только Compose-файл. |
| `.env.example` | Только шаблон переменных окружения. |
| `SHA256SUMS` | Контрольные суммы перечисленных файлов. |

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download
curl -fsSLO "$BASE/remnawave-subscription-gateway.tar.gz"
curl -fsSLO "$BASE/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf remnawave-subscription-gateway.tar.gz --strip-components=1
```

Если нужны только два файла, скачайте `docker-compose.yml` и `.env.example` таким же образом вместо архива и выполните ту же проверку `sha256sum`.

#### До первого стабильного релиза { #before-the-first-stable-release }

Возьмите файлы из ветки `dev` и используйте образ `dev`. Это только для тестирования:

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy
curl -fsSLO "$BASE/docker-compose.yml"
curl -fsSLO "$BASE/.env.example"
```

Затем задайте в `.env` `GATEWAY_IMAGE=ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev`. Теги `dev` и `sha-*` нельзя использовать в продакшене.

### 2. Настройте `.env`

```bash
cp .env.example .env && chmod 600 .env
openssl rand -hex 32     # POSTGRES_PASSWORD
openssl rand -hex 32     # optional MANAGEMENT_API_TOKEN (bootstrap only)
```

Отредактируйте `.env`: задайте `GATEWAY_IMAGE` (в продакшене закреплённую версию), `POSTGRES_PASSWORD` (пароля по умолчанию нет; Valkey работает без пароля в приватной сети), `REMNAWAVE_NETWORK` и `REMNAWAVE_SUBSCRIPTION_URL`, если они отличаются от значений по умолчанию, а также `MANAGEMENT_TRUSTED_HOSTS` с вашим доменом API. Каждая переменная описана в разделе [Переменные окружения](../configure/environment.md).

Убедитесь, что сеть Remnawave существует под именем из `REMNAWAVE_NETWORK`:

```bash
docker network ls | grep remnawave-network
```

#### `docker-compose.yml`

```yaml
--8<-- "deploy/docker-compose.yml"
```

#### `.env.example`

```bash
--8<-- "deploy/.env.example"
```

### 3. Запустите

```bash
docker compose config -q && docker compose up -d
docker compose ps
```

Шлюз слушает только loopback: порт подписки `3020`, порт управления `3021`. PostgreSQL и Valkey остаются в приватной сети. Миграции выполняются автоматически (`AUTO_MIGRATE=true`); шлюз запускается, даже если хранилище ещё не готово.

Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

### 4. Проверьте состояние и создайте токен

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON shows schemaReady, managementReady
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
```

Смысл полей готовности описан в разделе [Состояние и метрики](../operate/health.md), токены — в разделе [Аутентификация](../api/authentication.md). Удалите `MANAGEMENT_API_TOKEN` из `.env` после первого запуска: он нужен только для инициализации пустой установки.

### Дальнейшие шаги

- Направьте трафик через Nginx и откройте API управления: [интеграция с Remnawave](../integrate/remnawave.md) и [TLS](../integrate/tls.md).
- Закрепление версии, обновление, резервное копирование и откат: [Обновления](../operate/upgrades.md).
- Заблокируйте первое устройство: [Быстрый старт](../quickstart.md#5-block-a-device).
