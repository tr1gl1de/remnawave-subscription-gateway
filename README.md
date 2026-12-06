# Remnawave Subscription Gateway

English: [README.en.md](README.en.md)

Самостоятельно размещаемый шлюз перед страницей подписки [Remnawave](https://docs.rw). Он прозрачно проксирует запросы подписки, а для устройств, которые вы заблокировали по точной паре `(shortId, HWID)`, вместо настоящих нод отвечает валидной подпиской-заглушкой (HTTP 200). Отдельный HTTPS API управления управляет блокировками. Построен на официальном фреймворке [Laravel for Rust](https://laravel.com/rust/docs/installation).

Документация: [сайт](https://tr1gl1de.github.io/remnawave-subscription-gateway/) · [справочник API (OpenAPI)](https://tr1gl1de.github.io/remnawave-subscription-gateway/openapi/) · [вики](https://github.com/tr1gl1de/remnawave-subscription-gateway/wiki). Сайт и вики отражают ветку `dev`.

## Чем шлюз не является

- Он **не** отзывает доступ на уровне устройства. Блокировка заменяет ноды, которые клиент получает при следующем обновлении подписки. Уже экспортированные учётные данные продолжают работать, активные туннели не разрываются.
- HWID **сообщает клиент**, это не криптографическая аутентификация устройства. Изменённый клиент может прислать любое значение.
- Это не система биллинга, не маршрутизатор между несколькими панелями, не детектор злоупотреблений и не UI.
- По умолчанию действует fail-open: при сбое хранилища запросы проксируются без блокировки. См. [политику при сбоях](docs/configure/outage-policy.md).

## Быстрый старт

Установка из релизного архива (Docker Compose, Rust toolchain и клонирование не нужны) по инструкции [docs/install/docker-compose.md](docs/install/docker-compose.md).

## Ссылки

| Тема | Где |
|---|---|
| Установка | [Быстрый старт](docs/quickstart.md) |
| Интеграция с Remnawave и Nginx | [docs/integrate/remnawave.md](docs/integrate/remnawave.md), [docs/integrate/tls.md](docs/integrate/tls.md) |
| Переменные окружения | [docs/configure/environment.md](docs/configure/environment.md) |
| API управления | [docs/api/index.md](docs/api/index.md) |
| Протестированные версии | [docs/compatibility.md](docs/compatibility.md) |
| Эксплуатация | [docs/operate/health.md](docs/operate/health.md) |
| Участие в разработке | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Политика безопасности | [SECURITY.md](SECURITY.md) |
| Журнал изменений | [CHANGELOG.md](CHANGELOG.md) |

## Лицензия

Лицензия не предоставляется: исходный код опубликован для ознакомления, все права принадлежат владельцу.
