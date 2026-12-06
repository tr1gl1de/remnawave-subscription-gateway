# Установка через Docker Compose

Шлюз ставится как отдельный Compose-стек (шлюз, PostgreSQL, Valkey) рядом с Remnawave и подключается к сети Remnawave, чтобы ходить в Subscription Page. Нужен только Docker с Compose.

## Установка скриптом { #install-script }

Самый короткий путь: скрипт `install.sh` готовит каталог с Compose-стеком, `.env` и конфигом Nginx для домена API управления. Сертификат для домена скрипт ищет на сервере и, если не нашёл, предлагает выпустить его (Let's Encrypt, certbot). Если Nginx Remnawave настроен по частой схеме [`upstream json`](#upstream-json), скрипт готовит его изменение и **только после подтверждения** запускает шлюз и переключает Nginx на него, предварительно сохранив копию конфига (см. [Переключение Nginx скриптом](#script-nginx)). Без подтверждения ничего не запускается и Nginx не меняется.

!!! warning "Внимание"
    Стабильных релизов пока нет. До первого релиза скрипт сам переключается на сборку `:dev` (только для тестирования) и громко об этом предупреждает. Скачайте его из ветки `dev`.

Сначала скачайте и прочитайте скрипт, затем запустите:

```bash
curl -fsSLO https://raw.githubusercontent.com/tr1gl1de/remnawave-subscription-gateway/dev/deploy/install.sh
less install.sh
sudo bash install.sh
```

После первого релиза скрипт берётся по адресу `https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/install.sh` (он входит в `SHA256SUMS` релиза). Скрипт спросит только домен API управления; всё остальное определяется автоматически. Без вопросов: `sudo bash install.sh --api-domain gateway-api.example.com --yes`. Вывод скрипта выбирается на русском или английском (`--lang`), в терминале он цветной; `NO_COLOR` и `--no-color` цвета отключают, а в логах и пайпах их нет никогда.

### Параметры

| Параметр | По умолчанию | Назначение |
|---|---|---|
| `--api-domain` | спрашивается | Домен API управления (например `gateway-api.example.com`), строгая проверка формата. |
| `--dir` | `/opt/subscription-gateway` | Каталог установки. Если он существует и не пуст, нужен `--force`. |
| `--channel release\|dev` | `release` | Файлы последнего релиза с проверкой `SHA256SUMS`. Если релиза ещё нет, автоматический переход на `dev` (только для тестирования). Явный `--channel release` не переходит на `dev`. |
| `--version X.Y.Z` | последний | Конкретный релиз. |
| `--remnawave-dir` | `/opt/remnawave`, если там есть `.env` | Откуда читать `CUSTOM_SUB_PREFIX` и искать сертификаты. |
| `--fail-closed` | выключено | `FAIL_OPEN_ENABLED=false`, см. [Политика при сбоях](../configure/outage-policy.md). |
| `--force` | выключено | Переустановка в существующий каталог: compose-файл и конфиг Nginx перезаписываются, **`.env` никогда не перезаписывается**. |
| `--dry-run` | выключено | Только показать, что было бы сделано. |
| `--issue-cert` / `--no-issue-cert` | спрашивается | Выпустить сертификат Let's Encrypt для домена без вопроса / никогда не предлагать. С `--yes` выпуск идёт только с `--issue-cert`. |
| `--email` | спрашивается | E-mail для certbot. Пустой ответ с подтверждением даёт `--register-unsafely-without-email`. |
| `--webroot PATH` | нет | Выпуск через `certbot --webroot`; ваш Nginx должен отдавать `/.well-known/acme-challenge/` из `PATH`. Без него используется `--standalone` при свободном порте 80. |
| `--staging` | выключено | Тестовый CA Let's Encrypt (сертификат не доверенный). |
| `--lang ru\|en` | выбор при старте | Язык вывода. В терминале скрипт сначала предлагает `1) Русский  2) English` (по умолчанию по локали, Enter принимает), без терминала берёт язык локали молча. |
| `--no-color` | выключено | Вывод без цветов. Цвета включаются только в терминале и отключаются переменной `NO_COLOR` и `TERM=dumb`. |
| `--upgrade` | выключено | Обновить существующую установку из `--dir` (нужны `docker-compose.yml` и `.env`): резервные копии `docker-compose.yml`, `.env` и `nginx/gateway-api.conf` с суффиксом `.bak-<UTC-время>`, новый `docker-compose.yml`, в `.env` меняется только `GATEWAY_IMAGE`, недостающие ключи из нового `.env.example` дописываются с комментарием `# added by install.sh --upgrade`. Домен не спрашивается, ничего не запускается и не перезапускается. Работает с `--version`, `--channel`, `--dir`, `--force`, `--dry-run`; `dev` только явным `--channel dev` (автоматического перехода нет). Если образ уже целевой, ничего не меняется (кроме `--force`). Не сочетается с `--api-domain`, `--issue-cert`, `--fail-closed`, `--switch-nginx`, `--rollback-nginx`; Nginx при обновлении не трогается. Подробности: [Обновление скриптом](../operate/upgrades.md#upgrade-script). |
| `--switch-nginx` | спрашивается | Переключить Nginx Remnawave на шлюз (только вариант `upstream json`). В терминале скрипт всё равно показывает разницу и спрашивает; без терминала (`--yes`, cron, пайп) переключение идёт **только** с этим флагом. На существующей установке без `--api-domain` выполняет только шаг Nginx (как `--upgrade`, домен берётся из `MANAGEMENT_TRUSTED_HOSTS`). См. [Переключение Nginx скриптом](#script-nginx). |
| `--no-switch-nginx` | выключено | Не задавать вопрос о переключении: изменения только подготавливаются в `nginx/remnawave-nginx.conf.gateway` и `nginx/remnawave-nginx.diff`. |
| `--rollback-nginx` | выключено | Вернуть конфиг Nginx Remnawave, который был до первого переключения скриптом: показывает разницу, спрашивает (без терминала нужен `--yes`), восстанавливает файл на месте, `nginx -t`, перезагрузка Nginx. Шлюз не останавливается. Работает с `--dir` и `--dry-run`. |
| `--yes` | выключено | Без вопросов: значения по умолчанию, ошибка, если не указан домен. |

### Что делает скрипт

- Проверяет Docker, `docker compose` v2, `curl`, `openssl`, `sha256sum`.
- Скачивает `docker-compose.yml` и `.env.example`, создаёт `.env` (права 600, каталог 700) со случайным `POSTGRES_PASSWORD`, доменом в `MANAGEMENT_TRUSTED_HOSTS` и закреплённым образом.
- Определяет сеть `remnawave-network`, контейнер `*subscription-page*` (адрес и порт) и `CUSTOM_SUB_PREFIX` из `.env` Remnawave. Если вариантов несколько (контейнеры, сертификаты), в терминале показывает нумерованный выбор, Enter принимает лучший.
- Пишет `nginx/gateway-api.conf`: сервер домена управления (только `/api/v1/`, `limit_req`, проксирование на `127.0.0.1:3021`, остальное `404`).
- Проверяет `docker compose config -q`.
- Находит конфиг Nginx Remnawave и, если он в варианте `upstream json`, готовит его изменение и спрашивает, применить ли его сейчас ([Переключение Nginx скриптом](#script-nginx)).
- Выводит следующие шаги: сертификат (если не найден), запуск шлюза, переключение Nginx одной командой (если оно подготовлено, но не применено) или вручную (если конфиг не распознан), после переключения — проверку подписки и команду отката.

Чего скрипт **не делает**: не меняет файлы Remnawave, кроме конфига Nginx в распознанном варианте и только после подтверждения; не трогает Nginx другой структуры (для него печатается ссылка на [ручное переключение](#remnawave-nginx), а эталонный блок API лежит в `nginx/gateway-api.conf`); не останавливает Nginx; не ставит пакеты.

### Переключение Nginx скриптом { #script-nginx }

Скрипт автоматизирует только [вариант `upstream json`](#upstream-json): в конфиге Nginx Remnawave есть `upstream json { server 127.0.0.1:3010; }`, а `location /` блока `server` подписок содержит `proxy_pass http://json;`, `proxy_read_timeout`, `proxy_intercept_errors on;` и `error_page ... @redirect;` ровно по одному разу. При любой другой структуре скрипт ничего не меняет и не пишет, а печатает причину и ссылку на [ручное переключение](#remnawave-nginx). Он ничего не угадывает.

1. **Поиск.** Запущенный контейнер, в имени которого есть `nginx` и который монтирует файл в `/etc/nginx/conf.d/*.conf` или `/etc/nginx/nginx.conf` (`docker inspect`, раздел `Mounts`); запасной вариант — `<каталог Remnawave>/nginx.conf`, если его монтирует ровно один контейнер Nginx. Контейнер должен работать в сети хоста (`network_mode: host`), иначе `127.0.0.1` в upstream указывал бы внутрь контейнера, и автоматическое переключение не выполняется. Nginx, установленный прямо на хост (не в Docker), скрипт не переключает.
2. **Подготовка** (оригинал только читается). В каталоге установки появляются `nginx/remnawave-nginx.conf.gateway` (весь новый конфиг) и `nginx/remnawave-nginx.diff` (разница). Изменения те же, что в [варианте `upstream json`](#upstream-json): для fail-closed (`FAIL_OPEN_ENABLED=false`) нет `backup` и стоит `proxy_next_upstream off`. Блок `server` для API управления добавляется перед блоком с `default_server` (или в конец), только если для домена найден сертификат и он виден внутри контейнера Nginx через его монтирования (например, `/opt/remnawave/ssl` → `/etc/nginx/ssl`); если это тот же файл, что у домена подписок, его строки `ssl_*` копируются как есть. Иначе блок API не добавляется, скрипт предупреждает, и его остаётся добавить из `nginx/gateway-api.conf` вручную. Изменённые места помечены комментариями `# remnawave-subscription-gateway: …`: повторный запуск видит их и ничего не меняет.
3. **Вопрос.** В терминале скрипт показывает разницу и спрашивает `Переключить Nginx Remnawave на шлюз сейчас? [y/N]` (по умолчанию «нет»). Без терминала переключение идёт только с `--switch-nginx`; `--no-switch-nginx` пропускает вопрос.
4. **Шлюз должен быть готов**: `curl -fsS http://127.0.0.1:3021/readyz`. Если он не запущен, скрипт спрашивает `Запустить шлюз сейчас (docker compose up -d)? [Y/n]` и ждёт готовности до 60 секунд. Если шлюз так и не готов, Nginx не меняется.
5. **Сначала копия**: `<конфиг>.pre-gateway-<UTC-время>` (`cp -p`), путь записывается в `.nginx-backup` каталога установки. Если запись уже есть, откат по-прежнему ведёт к первой копии — конфигу до первого запуска скрипта.
6. **Замена на месте**: новый конфиг записывается в тот же файл (тот же inode, владелец и права; одиночный файл, смонтированный в контейнер, нельзя заменять переименованием).
7. **Проверка**: `docker exec <контейнер> nginx -t`. Если она не прошла, оригинал сразу возвращается из копии, Nginx не перезагружается, скрипт печатает вывод `nginx -t` и завершается с ошибкой. Если прошла — `nginx -s reload`.
8. В конце скрипт печатает команду проверки подписки через шлюз и команду отката.

Отложенное переключение и откат:

```bash
sudo bash install.sh --switch-nginx      # подготовить заново, показать разницу, спросить, переключить
sudo bash install.sh --rollback-nginx    # вернуть конфиг до первого переключения, nginx -t, reload
```

Обе команды принимают `--dir`, если установка не в `/opt/subscription-gateway`. Откат показывает разницу «сейчас → копия» и спрашивает подтверждение (без терминала нужен `--yes`); шлюз он не останавливает. Если `nginx -t` не проходит уже после восстановления (значит, сама копия не подходит текущему Nginx), скрипт громко сообщает об этом, оставляет файл восстановленным и Nginx не перезагружает. После успешного отката запись `.nginx-backup` переименовывается в `.nginx-backup.rolled-back-<время>`. `--upgrade` Nginx никогда не трогает.

### Поиск сертификата

Поиск только читает. Если установлен `certbot`, разбирается вывод `certbot certificates` (имя, домены, срок, пути); независимо от него просматриваются `/etc/letsencrypt/live/*/fullchain.pem` и типичные каталоги Remnawave (через `openssl x509 -ext subjectAltName -enddate`), поэтому работает и без certbot. Подходит сертификат с точным совпадением SAN или с `*.родитель`, закрывающим ровно одну метку (RFC 6125: `*.example.com` подходит `gateway-api.example.com`, но не `a.b.example.com`). Просроченные пропускаются, выбирается самый поздний срок. Найденные пути подставляются в `nginx/gateway-api.conf`; если сертификата нет и выпуск пропущен, там стоит `CHANGE_ME`, а скрипт печатает команду `certbot certonly`.

### Выпуск сертификата

Если подходящего сертификата нет, скрипт спросит `Выпустить сертификат Let's Encrypt для <домен>? [Y/n]` (только одиночный домен, HTTP-01; wildcard требует DNS-проверки и остаётся ручным: `certbot certonly --manual --preferred-challenges dns`). Перед выпуском проверяется, что домен резолвится в адрес этого сервера (`getent` и `ip addr`, без внешних сервисов); иначе предупреждение и вопрос с ответом «нет» по умолчанию. Если `certbot` не установлен, скрипт покажет команду установки (`apt`/`dnf`), но сам пакеты не ставит. Если порт 80 свободен, используется `--standalone`. Если он занят (например, Nginx Remnawave), скрипт ничего не останавливает: передайте `--webroot PATH` или выпустите сертификат вручную и запустите скрипт снова. Ключ нигде не выводится. После успеха в `nginx/gateway-api.conf` подставляются пути `/etc/letsencrypt/live/<домен>/`.

Дальше можно продолжить [ручной установкой](#ready-compose) или использовать то, что подготовил скрипт.

## Ручная установка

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
cd /opt/subscription-gateway   # каталог шлюза
docker compose config -q && docker compose up -d
docker compose ps
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON: schemaReady, managementReady
docker compose exec gateway gateway token:create   # токен API управления, показывается один раз
```

Миграции выполняются автоматически при старте. Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

### 4. Переключите Nginx Remnawave на шлюз { #remnawave-nginx }

Сам Remnawave (панель, ноды, Subscription Page) не меняется, адреса подписок у пользователей остаются прежними. Меняется только Nginx: домен подписок теперь проксируется в шлюз (`127.0.0.1:3020`), а Subscription Page остаётся запасным сервером.

**Какой файл менять.** Это `nginx.conf` вашей установки Remnawave, тот файл, который смонтирован в контейнер Nginx. В [эталонном примере](https://github.com/tr1gl1de/remnawave-subscription-gateway/tree/dev/examples/remnawave) он лежит рядом с `docker-compose.yml` Remnawave и подключён строкой `./nginx.conf:/etc/nginx/conf.d/default.conf:ro` в контейнер `remnawave-nginx`; каталог установки на вашем сервере в документации не фиксируется. Найти файл можно так (подставьте имя вашего контейнера Nginx, его видно в `docker ps`):

```bash
docker inspect <контейнер-nginx> --format '{{range .Mounts}}{{.Source}} -> {{.Destination}}{{"\n"}}{{end}}'
```

В строке с `.../conf.d/default.conf` (или с вашим `nginx.conf`) слева стоит путь на сервере. Сначала сделайте резервную копию: `cp -a nginx.conf nginx.conf.pre-gateway`.

Если подписки в вашем `nginx.conf` идут через `upstream json { server 127.0.0.1:3010; }` (частая конфигурация Subscription Page), сразу переходите к [варианту с `upstream json`](#upstream-json) — там правки короче, и их может сделать [скрипт установки](#script-nginx).

**Что изменить.** Ниже разница между типичным `nginx.conf` Remnawave и тем же файлом после подключения шлюза в режиме fail-open (красные строки `-` удаляются, зелёные `+` добавляются; номера строк у вас будут другими):

1. Upstream подписок: вместо одного `subscription_page` (`127.0.0.1:3010`) объявлен `subscription_gateway`: сначала шлюз `127.0.0.1:3020`, а Subscription Page (`3010`) оставлена запасным сервером (`backup`). Там же добавлены upstream `gateway_management` (порт управления `3021`) и зона `limit_req_zone gateway_api` для ограничения частоты запросов к API.
2. В `location /` домена подписок `proxy_pass` теперь указывает на `http://subscription_gateway`.
3. В том же `location` заданы короткие таймауты и `proxy_next_upstream error timeout` с двумя попытками (при сбое шлюза запрос уходит на запасной сервер), `proxy_intercept_errors` выключен, а перехват ошибок через `error_page ... @redirect` и сам `location @redirect` удалены: ответы шлюза должны доходить до клиента как есть.
4. В конце файла добавлен новый блок `server` для домена API управления (`gateway-api.example.com`): он отдаёт только `/api/v1/` и проксирует в `127.0.0.1:3021`. Замените домен и пути сертификата на свои.

```diff
--8<-- "examples/remnawave/nginx.fail-open.diff"
```

Для режима fail-closed (блокировки не обходятся) отличия такие: в `subscription_gateway` нет запасного сервера `127.0.0.1:3010`, а вместо `proxy_next_upstream error timeout` и `proxy_next_upstream_tries` стоит `proxy_next_upstream off`. Выбор режима и его связь с `FAIL_OPEN_ENABLED` описаны в [Политике при сбоях](../configure/outage-policy.md).

??? example "Разница для режима fail-closed"

    ```diff
    --8<-- "examples/remnawave/nginx.fail-closed.diff"
    ```

??? example "Полный nginx.conf после изменений (fail-open)"

    ```nginx
    --8<-- "examples/remnawave/after/remnawave/nginx.fail-open.conf"
    ```

??? example "Полный nginx.conf после изменений (fail-closed)"

    ```nginx
    --8<-- "examples/remnawave/after/remnawave/nginx.fail-closed.conf"
    ```

#### Вариант: `upstream json` { #upstream-json }

Частая конфигурация Subscription Page: Nginx работает в сети хоста, а домен подписок проксируется в `upstream json`:

```nginx
upstream json {
    server 127.0.0.1:3010;
}
```

Эти правки скрипт установки умеет сделать сам: с копией оригинала, подтверждением, `nginx -t`, автоматическим возвратом при ошибке и командой отката (`sudo bash install.sh --switch-nginx`, подробнее в разделе [Переключение Nginx скриптом](#script-nginx)). Ниже то же самое для ручного переключения.

Блок `server` домена подписок почти не меняется, правки в трёх местах (домены и пути сертификата ниже — примеры, подставьте свои). Строки `# remnawave-subscription-gateway: …` — комментарии-метки, по которым скрипт узнаёт уже применённое изменение; при ручной правке их можно не добавлять:

1. **`upstream json`**: первым сервером становится шлюз `127.0.0.1:3020`, Subscription Page `127.0.0.1:3010` остаётся запасным (`backup`). Если шлюз недоступен, подписки продолжают работать напрямую, но без блокировок (fail-open). Для fail-closed уберите строку с `backup`.
2. **`location /` домена подписок**: всё до `proxy_send_timeout` остаётся как было; `proxy_read_timeout 60s`, `proxy_intercept_errors on` и `error_page ... @redirect` заменяются короткими таймаутами, `proxy_next_upstream error timeout` и `proxy_intercept_errors off`. Блок `location @redirect` можно оставить — он просто перестаёт использоваться.
3. **Новый `server` для API управления** (`gateway-api.example.com` → `127.0.0.1:3021`, только `/api/v1/`). Если ваш сертификат выпущен на `*.example.com`, используйте его же: проверить можно командой `openssl x509 -in fullchain.pem -noout -ext subjectAltName` (нужна строка `DNS:*.example.com`). Для домена API нужна DNS-запись на этот сервер и `MANAGEMENT_TRUSTED_HOSTS=gateway-api.example.com` в настройках шлюза.

```diff
--8<-- "examples/remnawave/upstream-json/nginx.diff"
```

??? example "Полный пример после изменений (`upstream json`)"

    ```nginx
    --8<-- "examples/remnawave/upstream-json/after.conf"
    ```

Порядок: резервная копия `nginx.conf` → `docker compose up -d` шлюза и `curl -fsS http://127.0.0.1:3021/readyz` → проверка своей подписки через шлюз `curl -sS -o /dev/null -w '%{http_code}\n' -H 'User-Agent: Happ/1.0' http://127.0.0.1:3020/<shortUuid>` (ожидается `200`) → правки → `nginx -t && nginx -s reload`. Откат: верните копию `nginx.conf.pre-gateway` и снова `nginx -t && nginx -s reload`.

Проверьте и примените: `nginx -t && nginx -s reload` (если Nginx работает в контейнере, выполните то же через `docker exec <контейнер-nginx>`, например `docker exec remnawave-nginx nginx -t`).

Порядок проверки до переключения, откат и пояснения к конфигурациям описаны в разделе [Интеграция с Remnawave](../integrate/remnawave.md); сертификаты — в разделе [TLS](../integrate/tls.md).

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
cd /opt/subscription-gateway   # каталог шлюза
docker compose config -q && docker compose up -d
docker compose ps
```

Шлюз слушает только loopback: порт подписки `3020`, порт управления `3021`. PostgreSQL и Valkey остаются в приватной сети. Миграции выполняются автоматически (`AUTO_MIGRATE=true`); шлюз запускается, даже если хранилище ещё не готово.

Никогда не выполняйте `docker compose down -v` на установке с данными: это удалит тома.

### 4. Проверьте состояние и создайте токен

```bash
curl -fsS http://127.0.0.1:3021/healthz     # liveness
curl -fsS http://127.0.0.1:3021/readyz      # JSON shows schemaReady, managementReady
cd /opt/subscription-gateway   # каталог шлюза
docker compose exec gateway gateway token:create     # skip if MANAGEMENT_API_TOKEN is set
```

Смысл полей готовности описан в разделе [Состояние и метрики](../operate/health.md), токены — в разделе [Аутентификация](../api/authentication.md). Удалите `MANAGEMENT_API_TOKEN` из `.env` после первого запуска: он нужен только для инициализации пустой установки.

### Дальнейшие шаги

- Направьте трафик через Nginx и откройте API управления: [интеграция с Remnawave](../integrate/remnawave.md) и [TLS](../integrate/tls.md).
- Закрепление версии, обновление, резервное копирование и откат: [Обновления](../operate/upgrades.md).
- Заблокируйте первое устройство: [Быстрый старт](../quickstart.md#5-block-a-device).
