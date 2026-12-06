# Быстрый старт

Установка из релизного архива: Rust toolchain и исходники не нужны. Требуется только Docker с Compose.

!!! warning "Внимание"
    Стабильных релизов пока нет. Пока не вышел первый релиз `v*.*.*`, скачивать нечего: нужные файлы лежат в репозитории (`deploy/docker-compose.yml`, `deploy/.env.example` и `deploy/nginx/`), а образы являются сборками для разработки (`:dev`, `:sha-<short sha>`).

## 1-3. Установите и запустите

Скачивание релизного архива, настройка `.env` и запуск `docker compose up -d` описаны на одной странице: [Установка через Docker Compose](install/docker-compose.md). Каждая переменная описана в разделе [Переменные окружения](configure/environment.md).

## 4. Направьте трафик

Направьте домены подписки в Nginx на порт `3020` и откройте API управления по HTTPS. См. [интеграцию с Remnawave](integrate/remnawave.md) и [TLS](integrate/tls.md).

## 5. Заблокируйте устройство { #5-block-a-device }

```bash
curl -X POST https://gateway-api.example.com/api/v1/devices/block \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"shortId":"synthetic123","hwid":"synthetic-device-01","reason":"internal only","expiresAt":null}'
```

Устройство увидит заглушку после следующего обновления подписки. См. [API](api/index.md).

!!! note "Примечание"
    Удалите `MANAGEMENT_API_TOKEN` из `.env` после запуска шлюза: он нужен только для инициализации пустой установки. См. [Аутентификация](api/authentication.md).
