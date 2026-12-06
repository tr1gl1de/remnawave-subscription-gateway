# Установка через Docker Compose

Полная пошаговая установка шлюза как отдельного Compose-стека: шлюз, PostgreSQL и Valkey. Требуется только Docker с Compose; Rust toolchain и исходники не нужны. Стек не зависит от Compose-проекта Remnawave и лишь подключается к его Docker-сети, чтобы добраться до Subscription Page.

!!! warning "Внимание"
    Стабильных релизов пока нет. Ссылки на «последний релиз» ниже заработают после первого релиза `v*.*.*`. До тех пор берите файлы из ветки `dev` (см. [До первого стабильного релиза](#before-the-first-stable-release)); образ `dev` предназначен только для тестирования.

## Требования

- Docker с плагином Compose.
- Работающая установка Remnawave, Docker-сеть которой видна в `docker network ls` (по умолчанию `remnawave-network`).
- Домен для API управления (например, `gateway-api.example.com`), см. [TLS](../integrate/tls.md).

## 1. Скачайте файлы релиза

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

### До первого стабильного релиза { #before-the-first-stable-release }

Возьмите файлы из ветки `dev` и используйте образ `dev`. Это только для тестирования:

```bash
mkdir -p /opt/subscription-gateway && cd /opt/subscription-gateway
BASE=https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy
curl -fsSLO "$BASE/docker-compose.yml"
curl -fsSLO "$BASE/.env.example"
```

Затем задайте в `.env` `GATEWAY_IMAGE=ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev`. Теги `dev` и `sha-*` нельзя использовать в продакшене.

## 2. Настройте `.env`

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

### `docker-compose.yml`

```yaml
--8<-- "deploy/docker-compose.yml"
```

### `.env.example`

```bash
--8<-- "deploy/.env.example"
```

## 3. Запустите

```bash
docker compose config -q && docker compose up -d
docker compose ps
```

Шлюз слушает только loopback: порт подписки `3020`, порт управления `3021`. PostgreSQL и Valkey остаются в приватной сети. Миграции выполняются автоматически (`AUTO_MIGRATE=true`); шлюз запускается, даже если хранилище ещё не готово.

Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

## 4. Проверьте состояние и создайте токен

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON shows schemaReady, managementReady
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
```

Смысл полей готовности описан в разделе [Состояние и метрики](../operate/health.md), токены — в разделе [Аутентификация](../api/authentication.md). Удалите `MANAGEMENT_API_TOKEN` из `.env` после первого запуска: он нужен только для инициализации пустой установки.

## Дальнейшие шаги

- Направьте трафик через Nginx и откройте API управления: [интеграция с Remnawave](../integrate/remnawave.md) и [TLS](../integrate/tls.md).
- Закрепление версии, обновление, резервное копирование и откат: [Обновления](../operate/upgrades.md).
- Заблокируйте первое устройство: [Быстрый старт](../quickstart.md#5-block-a-device).
