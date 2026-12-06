# Чек-лист релиза

Для владельца репозитория. Продвижение `dev` в `main`, создание тега и публикация стабильного релиза — шаги только для владельца; ни автоматика, ни контрибьюторы их не выполняют. Стабильного релиза пока нет: первый запланирован как `0.1.0` (см. [журнал изменений](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CHANGELOG.md)).

## Образы и теги

| Источник | Workflow | Теги образа | Применение |
|---|---|---|---|
| Каждый push в `dev` | `publish-dev.yml` | `dev`, `sha-<short sha>` | Только тестирование. Никогда `latest`, никогда версия. |
| Тег `vX.Y.Z` на `main` | `release.yml` | `X.Y.Z`, `X.Y`, `latest` | Продакшен; закрепите `X.Y.Z` в `GATEWAY_IMAGE`. |

Оба собирают `linux/amd64` и `linux/arm64` с аттестациями SBOM и provenance. `release.yml` отказывается обрабатывать тег, коммит которого не в `main`, и создаёт **черновик** релиза на GitHub с `remnawave-subscription-gateway-vX.Y.Z.tar.gz` (Compose-файл, `.env.example`, `nginx/`, `openapi/`) и `SHA256SUMS`. Черновик публикуется вручную; его публикация запускает сборку сайта документации (`docs.yml`).

## 1. Перед продвижением (в `dev`)

- [ ] Все задачи CI зелёные на головном коммите `dev`: fmt, clippy, тесты с PostgreSQL и Valkey, `cargo deny`, сборка документации с офлайн-проверкой ссылок, экспорт и линтинг OpenAPI, сборка Docker со сканированием Trivy, сканирование секретов.
- [ ] Локально, на том же коммите: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` (с `GATEWAY_TEST_DATABASE_URL` и `GATEWAY_TEST_REDIS_URL`, см. [Contributing](https://github.com/tr1gl1de/remnawave-subscription-gateway/blob/dev/CONTRIBUTING.md)).
- [ ] `docker build -t rsg:e2e . && scripts/e2e.sh` проходит (настоящие PostgreSQL и Valkey, мок-апстрим, nginx).
- [ ] `scripts/validate-deploy.sh` проходит (`docker compose config` и `nginx -t` для обоих режимов).
- [ ] В `deploy/docker-compose.example.yml` (готовый compose из [установки](../install/docker-compose.md)) образ закреплён на `X.Y.Z`: `image: ghcr.io/tr1gl1de/remnawave-subscription-gateway:X.Y.Z`. Задача `verify` в `release.yml` не пропустит релиз без этого.
- [ ] `CHANGELOG.md`: перенесите `[Unreleased]` в `[X.Y.Z] - <date>`; отметьте миграции и несовместимые изменения.
- [ ] В [матрице совместимости](../compatibility.md) указано только то, что было проверено; ни одна строка не говорит «протестировано» без записанного прогона.
- [ ] В диффе нет настоящих доменов, IP, токенов и учётных данных (только `example.com`, `203.0.113.0/24`).

## 2. Продвижение и тег (владелец)

1. Откройте pull request `dev` → `main`, проведите ревью и выполните слияние.
2. Поставьте тег на коммит слияния в `main`: `git tag -a vX.Y.Z -m "vX.Y.Z" && git push origin vX.Y.Z`.
3. Дождитесь `release.yml`: задачи `verify`, `image` и `bundle` должны пройти.

## 3. Проверьте артефакты

- [ ] `docker pull ghcr.io/<owner>/remnawave-subscription-gateway:X.Y.Z` работает для amd64 и arm64.
- [ ] `gh attestation verify oci://ghcr.io/<owner>/remnawave-subscription-gateway:X.Y.Z --owner <owner>` проходит успешно.
- [ ] Скачайте архив из черновика релиза и `SHA256SUMS`; `sha256sum -c SHA256SUMS` проходит; архив содержит `docker-compose.yml`, `.env.example`, `nginx/` и `openapi/`.
- [ ] На staging-хосте с обычной настройкой Docker: выполните [быстрый старт](../quickstart.md) с архивом, `docker compose up -d`, затем `/healthz`, `/readyz` (`managementReady: true`), блокировку и разблокировку через API и `docker compose stop postgres valkey`, чтобы увидеть выбранный режим при сбое.
- [ ] Опубликуйте черновик релиза, затем проверьте, что сайт документации пересобран.

## 4. После релиза

- [ ] Путь обновления на staging с предыдущей версии: резервная копия, смена `GATEWAY_IMAGE`, `docker compose up -d`, миграции применяются автоматически ([Обновления](upgrades.md)).
- [ ] План отката известен: предыдущий тег образа или восстановление резервной копии до обновления, если релиз указывает, что его миграция необратима.

## Не протестировано до 0.1.0

Это **не** проверялось проектом, и владельцу следует проверить это, прежде чем полагаться на это в продакшене:

| Область | Статус |
|---|---|
| Реальные VPN-клиенты (Happ, INCY, OneXray, GUI на Mihomo, Stash, приложения sing-box) на устройствах | NOT TESTED. Только файлы заглушек проверены ядрами mihomo 1.19.34, xray 26.11.9 и sing-box 1.14.6 ([Совместимость](../compatibility.md)). |
| Реальная установка Remnawave и страница подписки | NOT TESTED. Поведение Remnawave прочитано из его исходного кода; тесты используют мок-апстрим. |
| TLS с реальными сертификатами и Certbot | NOT TESTED. Примеры Nginx проверены только через `nginx -t` и самоподписанным сертификатом ([TLS](../integrate/tls.md)). |
| `deploy/docker-compose.yml` на обычном хосте Docker | NOT TESTED сквозным образом. Проверен только синтаксис; сквозной набор запускал те же образы через `docker run` в общем сетевом пространстве имён, потому что bridge-сеть зависает на машине разработчика. |
| Release workflow (`release.yml`), мультиархитектурные образы, аттестации, архив | NOT RUN: тег ещё не отправлялся. |
| Производительность на боевом оборудовании | NOT MEASURED. [Бенчмарки](benchmarks.md) — один прогон на машине разработчика. |
