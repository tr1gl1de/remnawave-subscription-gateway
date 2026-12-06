#!/usr/bin/env bash
# Remnawave Subscription Gateway installer: prepares a Docker Compose stack. It starts the stack and
# switches the Remnawave Nginx to the gateway only after an explicit confirmation (or --switch-nginx).
#
#   curl -fsSLO https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/install.sh
#   less install.sh        # read it before you run it
#   sudo bash install.sh
#
# The only required input is the management API domain (asked if missing). Everything else is
# autodetected. Certificates are only read. The Remnawave Nginx config (only the common
# `upstream json` setup) is changed only after confirmation: backup first, nginx -t with automatic
# restore, rollback with: sudo bash install.sh --rollback-nginx
# Output is available in Russian and English (--lang ru|en); colors only on a terminal.
# Upgrade of an existing installation: sudo bash install.sh --upgrade (never restarts anything).
# Documentation: docs/install/docker-compose.md, docs/operate/upgrades.md
set -euo pipefail

REPO="tr1gl1de/remnawave-subscription-gateway"
IMAGE_BASE="ghcr.io/${REPO}"
SEP=$'\037'

DIR="/opt/subscription-gateway"
API_DOMAIN=""
CHANNEL=""            # empty = default (release, falls back to dev when no release exists)
VERSION=""
REMNAWAVE_DIR=""
FAIL_CLOSED=0
FORCE=0
DRY_RUN=0
YES=0
ISSUE_CERT=0
NO_ISSUE=0
EMAIL=""
WEBROOT=""
STAGING=0
CERT_ISSUED=0
UPGRADE=0
SWITCH_NGINX=0
NO_SWITCH_NGINX=0
ROLLBACK_NGINX=0
SWITCH_ONLY=0
GW_STARTED=0

TMP=""
cleanup() { if [ -n "$TMP" ]; then rm -rf "$TMP"; fi; return 0; }
trap cleanup EXIT

# ----------------------------------------------------------- language and colors
# Every user-facing string lives in the two catalogs below; msg KEY [args...] prints it with printf.
declare -A M_en M_ru

M_en[w_prefix]="WARNING: ";                      M_ru[w_prefix]="ВНИМАНИЕ: "
M_en[e_prefix]="ERROR: ";                        M_ru[e_prefix]="ОШИБКА: "
M_en[step_1]="1/6 Checking the environment";     M_ru[step_1]="1/6 Проверка окружения"
M_en[step_2]="2/6 Downloading files";            M_ru[step_2]="2/6 Загрузка файлов"
M_en[step_3]="3/6 Configuring";                  M_ru[step_3]="3/6 Настройка"
M_en[step_4]="4/6 Certificate";                  M_ru[step_4]="4/6 Сертификат"
M_en[step_5]="5/6 Remnawave Nginx";              M_ru[step_5]="5/6 Nginx Remnawave"
M_en[step_6]="6/6 Done";                         M_ru[step_6]="6/6 Готово"
M_en[step_dry]="Dry run";                        M_ru[step_dry]="Пробный запуск"

M_en[err_needs_value]="%s needs a value";        M_ru[err_needs_value]="для %s нужно значение"
M_en[err_unknown_opt]="unknown option: %s";      M_ru[err_unknown_opt]="неизвестный параметр: %s"
M_en[err_channel]="--channel must be release or dev"
M_ru[err_channel]="--channel должен быть release или dev"
M_en[err_version]="--version must look like 1.2.3"
M_ru[err_version]="--version должен выглядеть как 1.2.3"
M_en[err_version_dev]="--version cannot be combined with --channel dev"
M_ru[err_version_dev]="--version нельзя сочетать с --channel dev"
M_en[err_dir_abs]="--dir must be an absolute path"
M_ru[err_dir_abs]="--dir должен быть абсолютным путём"
M_en[err_dir_chars]="--dir contains unsupported characters"
M_ru[err_dir_chars]="--dir содержит недопустимые символы"
M_en[err_issue_excl]="--issue-cert and --no-issue-cert exclude each other"
M_ru[err_issue_excl]="--issue-cert и --no-issue-cert несовместимы"
M_en[err_email]="invalid --email";               M_ru[err_email]="некорректный --email"
M_en[err_webroot]="--webroot must be an absolute path without special characters"
M_ru[err_webroot]="--webroot должен быть абсолютным путём без специальных символов"

M_en[err_tool]="required tool not found: %s";    M_ru[err_tool]="не найден необходимый инструмент: %s"
M_en[err_compose]="docker compose v2 is required (the 'docker compose' plugin)"
M_ru[err_compose]="нужен docker compose v2 (плагин 'docker compose')"
M_en[err_docker]="cannot talk to Docker: run as root or as a member of the docker group"
M_ru[err_docker]="нет доступа к Docker: запустите от root или от члена группы docker"
M_en[err_exists]="%s already exists; use --force to reinstall (the existing .env is kept)"
M_ru[err_exists]="%s уже существует; для переустановки используйте --force (существующий .env сохраняется)"
M_en[ok_env]="Docker and Docker Compose are available"
M_ru[ok_env]="Docker и Docker Compose доступны"
M_en[ok_domain]="API domain: %s";                M_ru[ok_domain]="Домен API: %s"

M_en[p_domain]="Management API domain (for example gateway-api.example.com): "
M_ru[p_domain]="Домен API управления (например gateway-api.example.com): "
M_en[err_domain_required]="management API domain is required: bash install.sh --api-domain gateway-api.example.com"
M_ru[err_domain_required]="нужен домен API управления: bash install.sh --api-domain gateway-api.example.com"
M_en[err_domain_invalid]="invalid domain: %s";   M_ru[err_domain_invalid]="некорректный домен: %s"
M_en[p_choose]="Choose [1]: ";                   M_ru[p_choose]="Выбор [1]: "
M_en[choose_sub]="Several subscription-page containers found:"
M_ru[choose_sub]="Найдено несколько контейнеров subscription-page:"
M_en[choose_cert]="Several certificates cover %s (latest expiry first):"
M_ru[choose_cert]="Домен %s покрывают несколько сертификатов (сначала самый поздний срок):"
M_en[warn_no_network]="Docker network 'remnawave-network' not found; keeping the default, check REMNAWAVE_NETWORK in .env"
M_ru[warn_no_network]="Docker-сеть 'remnawave-network' не найдена; оставлено значение по умолчанию, проверьте REMNAWAVE_NETWORK в .env"
M_en[warn_cert_paths]="certificate paths contain unsupported characters; using placeholders in the Nginx config"
M_ru[warn_cert_paths]="пути сертификата содержат недопустимые символы; в конфиге Nginx оставлены заглушки"

M_en[cs_found]="%s (%s), expires %s, %s";        M_ru[cs_found]="%s (%s), действует до %s, %s"
M_en[cs_issued]=" (issued now by certbot)";      M_ru[cs_issued]=" (выпущен сейчас через certbot)"
M_en[cs_none]="not found";                       M_ru[cs_none]="не найден"
M_en[cert_label]="%s: %s (expires %s)";          M_ru[cert_label]="%s: %s (действует до %s)"
M_en[v_none]="none";                             M_ru[v_none]="нет"
M_en[v_sub_none]="not detected, default kept";   M_ru[v_sub_none]="не обнаружена, оставлено по умолчанию"
M_en[v_net_none]="not found, default kept";      M_ru[v_net_none]="не найдена, оставлено по умолчанию"
M_en[v_prefix]="  prefix: %s";                   M_ru[v_prefix]="  префикс: %s"
M_en[v_see_certbot]="see: certbot certificates"; M_ru[v_see_certbot]="см.: certbot certificates"

M_en[dry_head]="DRY RUN: nothing is written or downloaded."
M_ru[dry_head]="ПРОБНЫЙ ЗАПУСК: ничего не записывается и не скачивается."
M_en[dry_install]="would install into: %s (channel: %s%s)"
M_ru[dry_install]="установка пошла бы в: %s (канал: %s%s)"
M_en[dry_version]=", version %s";                M_ru[dry_version]=", версия %s"
M_en[dry_write]="would write: docker-compose.yml, .env (kept if present), nginx/gateway-api.conf"
M_ru[dry_write]="были бы записаны: docker-compose.yml, .env (сохраняется, если есть), nginx/gateway-api.conf"
M_en[dry_domain]="API domain: %s";               M_ru[dry_domain]="Домен API: %s"
M_en[dry_net]="Remnawave network: %s (found: %s)"
M_ru[dry_net]="Сеть Remnawave: %s (найдена: %s)"
M_en[dry_sub]="Subscription Page URL: %s";       M_ru[dry_sub]="Адрес Subscription Page: %s"
M_en[dry_prefix]="Subscription path prefix: %s"; M_ru[dry_prefix]="Префикс пути подписки: %s"
M_en[dry_cert]="Certificate: %s";                M_ru[dry_cert]="Сертификат: %s"
M_en[dry_offer]="would offer to issue a Let's Encrypt certificate for %s"
M_ru[dry_offer]="было бы предложено выпустить сертификат Let's Encrypt для %s"

M_en[err_dl_release]="could not download the release files from %s (does that release exist? use --channel dev for a testing build)"
M_ru[err_dl_release]="не удалось скачать файлы релиза из %s (такой релиз существует? для тестовой сборки используйте --channel dev)"
M_en[warn_no_release]="no release found yet; falling back to the dev channel"
M_ru[warn_no_release]="релизов пока нет; переключаюсь на канал dev"
M_en[err_sums_list]="SHA256SUMS does not list %s"
M_ru[err_sums_list]="в SHA256SUMS нет записи для %s"
M_en[err_checksum]="checksum verification failed; nothing was installed"
M_ru[err_checksum]="проверка контрольных сумм не пройдена; ничего не установлено"
M_en[err_unpinned]="release .env.example is not pinned to a version"
M_ru[err_unpinned]="в .env.example релиза образ не закреплён на версии"
M_en[warn_dev]="DEV CHANNEL: development build, for TESTING ONLY. Do not use in production."
M_ru[warn_dev]="КАНАЛ DEV: сборка для разработки, ТОЛЬКО ДЛЯ ТЕСТИРОВАНИЯ. Не используйте в продакшене."
M_en[err_dl]="download failed: %s";              M_ru[err_dl]="не удалось скачать: %s"
M_en[ok_dl_release]="Release files downloaded, checksums verified"
M_ru[ok_dl_release]="Файлы релиза скачаны, контрольные суммы сошлись"
M_en[ok_dl_dev]="Files downloaded (dev channel)"
M_ru[ok_dl_dev]="Файлы скачаны (канал dev)"

M_en[ok_config]="docker-compose.yml and .env written to %s"
M_ru[ok_config]="docker-compose.yml и .env записаны в %s"
M_en[env_created]="created";                     M_ru[env_created]="создан"
M_en[env_kept]="kept (existing .env was not modified)"
M_ru[env_kept]="сохранён (существующий .env не изменён)"
M_en[warn_trusted]="existing .env: MANAGEMENT_TRUSTED_HOSTS does not list %s; check it"
M_ru[warn_trusted]="существующий .env: MANAGEMENT_TRUSTED_HOSTS не содержит %s; проверьте"

M_en[ok_cert_found]="Certificate found: %s"
M_ru[ok_cert_found]="Сертификат найден: %s"
M_en[info_cert_none]="No certificate covering %s was found"
M_ru[info_cert_none]="Сертификат для %s не найден"
M_en[ok_nginx]="Nginx server block written: %s (not applied)"
M_ru[ok_nginx]="Серверный блок Nginx записан: %s (не применён)"
M_en[err_compose_config]="docker compose config failed in %s; check docker-compose.yml and .env"
M_ru[err_compose_config]="docker compose config завершился ошибкой в %s; проверьте docker-compose.yml и .env"

M_en[q_issue]="Issue a Let's Encrypt certificate for %s? [Y/n] "
M_ru[q_issue]="Выпустить сертификат Let's Encrypt для %s? [Y/n] "
M_en[warn_certbot_apt]="certbot is not installed. Install it yourself: sudo apt install certbot"
M_ru[warn_certbot_apt]="certbot не установлен. Установите его сами: sudo apt install certbot"
M_en[warn_certbot_dnf]="certbot is not installed. Install it yourself: sudo dnf install certbot"
M_ru[warn_certbot_dnf]="certbot не установлен. Установите его сами: sudo dnf install certbot"
M_en[warn_certbot_other]="certbot is not installed. Install it with your package manager (https://certbot.eff.org/)"
M_ru[warn_certbot_other]="certbot не установлен. Установите его менеджером пакетов (https://certbot.eff.org/)"
M_en[warn_dns_unresolved]="%s does not resolve yet"
M_ru[warn_dns_unresolved]="%s пока не резолвится"
M_en[warn_dns_mismatch]="%s resolves to %s, which is not an address of this server (behind NAT or a proxy this can be fine)"
M_ru[warn_dns_mismatch]="%s резолвится в %s, это не адрес этого сервера (за NAT или прокси это может быть нормально)"
M_en[q_dns_continue]="Continue with issuance anyway? [y/N] "
M_ru[q_dns_continue]="Всё равно продолжить выпуск? [y/N] "
M_en[warn_issue_skipped]="certificate issuance skipped"
M_ru[warn_issue_skipped]="выпуск сертификата пропущен"
M_en[warn_webroot_dir]="--webroot %s is not a directory; certificate issuance skipped"
M_ru[warn_webroot_dir]="--webroot %s не является каталогом; выпуск сертификата пропущен"
M_en[warn_port80]="TCP port 80 is busy (probably your Nginx). The script does not stop Nginx to issue a certificate. Options:"
M_ru[warn_port80]="TCP-порт 80 занят (вероятно, вашим Nginx). Для выпуска сертификата скрипт Nginx не останавливает. Варианты:"
M_en[warn_port80_a]="  1) rerun with --webroot PATH, where PATH is served by your Nginx for /.well-known/acme-challenge/"
M_ru[warn_port80_a]="  1) запустите снова с --webroot PATH, где PATH отдаётся вашим Nginx по /.well-known/acme-challenge/"
M_en[warn_port80_b]="  2) run certbot yourself (for example a DNS challenge or your Nginx plugin), then rerun this script"
M_ru[warn_port80_b]="  2) запустите certbot сами (например, DNS-проверку или плагин Nginx), затем снова этот скрипт"
M_en[p_email]="E-mail for Let's Encrypt expiry notices (empty = none): "
M_ru[p_email]="E-mail для уведомлений Let's Encrypt о сроке действия (пусто = без уведомлений): "
M_en[warn_email_invalid]="invalid e-mail; certificate issuance skipped"
M_ru[warn_email_invalid]="некорректный e-mail; выпуск сертификата пропущен"
M_en[q_no_email]="Continue without an e-mail (no expiry notices)? [y/N] "
M_ru[q_no_email]="Продолжить без e-mail (без уведомлений о сроке)? [y/N] "
M_en[warn_need_email]="certificate issuance skipped: pass --email ADDRESS"
M_ru[warn_need_email]="выпуск сертификата пропущен: укажите --email ADDRESS"
M_en[warn_staging]="using the Let's Encrypt STAGING CA: the certificate will not be trusted by clients"
M_ru[warn_staging]="используется тестовый CA Let's Encrypt (STAGING): клиенты не будут доверять сертификату"
M_en[info_running]="Running: %s";                M_ru[info_running]="Выполняю: %s"
M_en[warn_certbot_failed]="certbot failed; continuing without a certificate (see its output above)"
M_ru[warn_certbot_failed]="certbot завершился ошибкой; продолжаю без сертификата (см. его вывод выше)"
M_en[warn_no_fullchain]="certbot reported success but %s was not found"
M_ru[warn_no_fullchain]="certbot сообщил об успехе, но %s не найден"

M_en[sum_head]="Installed into %s (not started)."
M_ru[sum_head]="Установлено в %s (не запущено)."
M_en[k_channel]="  channel:       ";              M_ru[k_channel]="  канал:         "
M_en[k_env]="  .env:          ";                  M_ru[k_env]="  .env:          "
M_en[k_domain]="  API domain:    ";               M_ru[k_domain]="  домен API:     "
M_en[k_network]="  network:       ";              M_ru[k_network]="  сеть:          "
M_en[k_sub]="  subscription:  ";                  M_ru[k_sub]="  подписки:      "
M_en[k_cert]="  certificate:   ";                  M_ru[k_cert]="  сертификат:    "
M_en[ns_head]="Next steps:";                     M_ru[ns_head]="Что дальше:"
M_en[ns_cert]="Get a certificate for %s (not issued by this script), then fix the CHANGE_ME paths in %s:"
M_ru[ns_cert]="Получите сертификат для %s (скрипт его не выпускал), затем исправьте пути CHANGE_ME в %s:"
M_en[ns_wild]="(wildcard instead:"
M_ru[ns_wild]="(вместо этого wildcard:"
M_en[ns_nginx]="Configure Nginx yourself (the script switches only the recognized upstream json setup). Reference server block with the certificate paths:"
M_ru[ns_nginx]="Настройте Nginx сами (скрипт переключает только распознанный вариант upstream json). Эталонный серверный блок с путями сертификата:"
M_en[ns_nginx_file]="%s   (steps: docs/install/docker-compose.md, section \"Switch the Remnawave Nginx\")"
M_ru[ns_nginx_file]="%s   (шаги: docs/install/docker-compose.md, раздел «Переключите Nginx Remnawave на шлюз»)"
M_en[ns_start]="Start the gateway and check it:"
M_ru[ns_start]="Запустите шлюз и проверьте его:"
M_en[ns_token]="Then create an API token:";      M_ru[ns_token]="Затем создайте токен API:"
M_en[sum_head_up]="Installed into %s; the gateway is running and the Remnawave Nginx is switched to it."
M_ru[sum_head_up]="Установлено в %s; шлюз запущен, Nginx Remnawave переключён на него."
M_en[sum_head_started]="Installed into %s; the gateway was started, the Remnawave Nginx is not switched."
M_ru[sum_head_started]="Установлено в %s; шлюз запущен, Nginx Remnawave не переключён."
M_en[k_nginx]="  Nginx:         ";                M_ru[k_nginx]="  Nginx:         "
M_en[v_ngx_switched]="switched to the gateway (rollback target: %s)"
M_ru[v_ngx_switched]="переключён на шлюз (откат вернёт: %s)"
M_en[v_ngx_prepared]="change prepared, not applied"
M_ru[v_ngx_prepared]="изменения подготовлены, не применены"
M_en[v_ngx_applied]="already switched to the gateway"
M_ru[v_ngx_applied]="уже переключён на шлюз"
M_en[v_ngx_manual]="not changed (switch it by hand)"
M_ru[v_ngx_manual]="не изменён (переключите вручную)"
M_en[ns_ngx_check]="Check a subscription through the gateway (expect 200):"
M_ru[ns_ngx_check]="Проверьте подписку через шлюз (ожидается 200):"
M_en[ns_ngx_rollback]="If something is wrong, roll Nginx back to the config from before the script:"
M_ru[ns_ngx_rollback]="Если что-то не так, верните Nginx к конфигу до запуска скрипта:"
M_en[ns_ngx_switch]="Switch the Remnawave Nginx to the gateway (backup, nginx -t, automatic restore on failure; review first: %s):"
M_ru[ns_ngx_switch]="Переключите Nginx Remnawave на шлюз (резервная копия, nginx -t, автоматический возврат при ошибке; сначала посмотрите: %s):"
M_en[ns_api_manual]="The management API server block was not added to Nginx automatically; add it by hand:"
M_ru[ns_api_manual]="Блок server для API управления не добавлен в Nginx автоматически; добавьте его вручную:"

M_en[err_conflict]="%s cannot be combined with %s"
M_ru[err_conflict]="%s нельзя сочетать с %s"
M_en[n_step_1]="1/3 Checking the installation";  M_ru[n_step_1]="1/3 Проверка установки"
M_en[n_step_2]="2/3 Remnawave Nginx";            M_ru[n_step_2]="2/3 Nginx Remnawave"
M_en[n_step_3]="3/3 Result";                     M_ru[n_step_3]="3/3 Итог"
M_en[r_step]="Rollback of the Remnawave Nginx";  M_ru[r_step]="Откат Nginx Remnawave"
M_en[choose_ngx]="Several Nginx configs found:"
M_ru[choose_ngx]="Найдено несколько конфигов Nginx:"
M_en[ok_ngx_found]="Remnawave Nginx config: %s (container %s, network mode %s)"
M_ru[ok_ngx_found]="Конфиг Nginx Remnawave: %s (контейнер %s, сетевой режим %s)"
M_en[ok_ngx_found_nc]="Remnawave Nginx config: %s (no running Nginx container mounts it)"
M_ru[ok_ngx_found_nc]="Конфиг Nginx Remnawave: %s (ни один запущенный контейнер Nginx его не монтирует)"
M_en[warn_ngx_none]="Remnawave Nginx config not found (no running container with nginx in its name mounts a /etc/nginx config); Nginx is left as is"
M_ru[warn_ngx_none]="конфиг Nginx Remnawave не найден (ни один запущенный контейнер с nginx в имени не монтирует конфиг /etc/nginx); Nginx не изменён"
M_en[warn_ngx_ambiguous]="several Nginx configs with upstream json found and there is no terminal to choose; Nginx is left as is"
M_ru[warn_ngx_ambiguous]="найдено несколько конфигов Nginx с upstream json, а терминала для выбора нет; Nginx не изменён"
M_en[warn_ngx_network]="Nginx container %s does not use the host network (network mode: %s): 127.0.0.1 upstreams would point into the container. Automatic switching is refused; Nginx is left as is"
M_ru[warn_ngx_network]="контейнер Nginx %s не в сети хоста (сетевой режим: %s): upstream 127.0.0.1 указывал бы внутрь контейнера. Автоматическое переключение не выполняется; Nginx не изменён"
M_en[warn_ngx_unrec]="the Remnawave Nginx config is not the recognized upstream json setup (%s); nothing was changed or written"
M_ru[warn_ngx_unrec]="конфиг Nginx Remnawave не совпадает с распознаваемым вариантом upstream json (%s); ничего не изменено и не записано"
M_en[ngx_docs]="Switch it by hand: docs/install/docker-compose.md#remnawave-nginx"
M_ru[ngx_docs]="Переключите вручную: docs/install/docker-compose.md#remnawave-nginx"
M_en[info_ngx_applied]="%s is already switched to the gateway (marker comments found); nothing changed"
M_ru[info_ngx_applied]="%s уже переключён на шлюз (найдены комментарии-метки); ничего не изменено"
M_en[warn_ngx_api_nocert]="no certificate for %s: the management API server block is not added to the Nginx config"
M_ru[warn_ngx_api_nocert]="нет сертификата для %s: блок server API управления в конфиг Nginx не добавлен"
M_en[warn_ngx_api_unmapped]="certificate %s is not visible inside the Nginx container %s (not under any of its mounts): the management API server block is not added"
M_ru[warn_ngx_api_unmapped]="сертификат %s не виден внутри контейнера Nginx %s (не входит ни в одно его монтирование): блок server API управления не добавлен"
M_en[warn_ngx_api_exists]="the Nginx config already has a server block for %s; the management API block is not added"
M_ru[warn_ngx_api_exists]="в конфиге Nginx уже есть блок server для %s; блок API управления не добавлен"
M_en[warn_ngx_api_nodomain]="no valid management API domain (MANAGEMENT_TRUSTED_HOSTS in .env): the API server block is not added"
M_ru[warn_ngx_api_nodomain]="нет корректного домена API управления (MANAGEMENT_TRUSTED_HOSTS в .env): блок server API не добавлен"
M_en[warn_ngx_api_nolisten]="the subscription server block has no listen line to copy: the API server block is not added"
M_ru[warn_ngx_api_nolisten]="в блоке server подписок нет строки listen для копирования: блок server API не добавлен"
M_en[ok_ngx_prepared]="Nginx change prepared (the original is unchanged): %s, diff: %s"
M_ru[ok_ngx_prepared]="Изменения Nginx подготовлены (оригинал не изменён): %s, разница: %s"
M_en[dry_ngx]="would prepare this change of %s and ask before applying it:"
M_ru[dry_ngx]="было бы подготовлено такое изменение %s, с вопросом перед применением:"
M_en[q_ngx_switch]="Switch the Remnawave Nginx to the gateway now? [y/N] "
M_ru[q_ngx_switch]="Переключить Nginx Remnawave на шлюз сейчас? [y/N] "
M_en[info_ngx_not_switched]="Nginx was not changed."
M_ru[info_ngx_not_switched]="Nginx не изменён."
M_en[warn_ngx_no_container]="no running Nginx container mounts %s, so it cannot be tested and reloaded; Nginx is left as is"
M_ru[warn_ngx_no_container]="ни один запущенный контейнер Nginx не монтирует %s, проверить и перезагрузить его нельзя; Nginx не изменён"
M_en[warn_ngx_not_ready]="the gateway is not ready (curl http://127.0.0.1:3021/readyz failed)"
M_ru[warn_ngx_not_ready]="шлюз не готов (curl http://127.0.0.1:3021/readyz не прошёл)"
M_en[q_ngx_start]="Start the gateway now (docker compose up -d)? [Y/n] "
M_ru[q_ngx_start]="Запустить шлюз сейчас (docker compose up -d)? [Y/n] "
M_en[info_ngx_wait]="Waiting up to %s s for the gateway to become ready..."
M_ru[info_ngx_wait]="Жду готовности шлюза до %s с..."
M_en[warn_ngx_up_failed]="docker compose up -d failed; Nginx is left as is"
M_ru[warn_ngx_up_failed]="docker compose up -d завершился ошибкой; Nginx не изменён"
M_en[warn_ngx_untouched]="the gateway is not ready; Nginx is left as is"
M_ru[warn_ngx_untouched]="шлюз не готов; Nginx не изменён"
M_en[ok_ngx_ready]="Gateway is ready";                M_ru[ok_ngx_ready]="Шлюз готов"
M_en[warn_ngx_changed]="%s changed after the preparation; Nginx is left as is, run the script again"
M_ru[warn_ngx_changed]="%s изменился после подготовки; Nginx не изменён, запустите скрипт снова"
M_en[ok_ngx_backup]="Backup of the current config: %s"
M_ru[ok_ngx_backup]="Резервная копия текущего конфига: %s"
M_en[info_ngx_first]="An earlier backup is recorded; the rollback keeps restoring the first one (the config from before the script): %s"
M_ru[info_ngx_first]="Уже записана более ранняя копия; откат по-прежнему вернёт первую (конфиг до запуска скрипта): %s"
M_en[ok_ngx_written]="%s replaced in place (same file, owner and mode)"
M_ru[ok_ngx_written]="%s заменён на месте (тот же файл, владелец и права)"
M_en[err_ngx_backup]="could not make the backup %s; Nginx is left as is"
M_ru[err_ngx_backup]="не удалось сделать резервную копию %s; Nginx не изменён"
M_en[err_ngx_write]="could not write %s"
M_ru[err_ngx_write]="не удалось записать %s"
M_en[ok_ngx_test]="nginx -t passed";                  M_ru[ok_ngx_test]="nginx -t пройден"
M_en[err_ngx_test]="nginx -t failed (output above); %s was restored from %s, Nginx was not reloaded"
M_ru[err_ngx_test]="nginx -t не пройден (вывод выше); %s восстановлен из %s, Nginx не перезагружался"
M_en[err_ngx_reload]="nginx -s reload failed (output above); %s was restored from %s"
M_ru[err_ngx_reload]="nginx -s reload не выполнен (вывод выше); %s восстановлен из %s"
M_en[ok_ngx_reloaded]="Nginx reloaded: subscriptions now go through the gateway"
M_ru[ok_ngx_reloaded]="Nginx перезагружен: подписки идут через шлюз"
M_en[err_rb_none]="no Nginx backup record %s: nothing to roll back (the script has not switched Nginx here)"
M_ru[err_rb_none]="нет записи о резервной копии Nginx %s: откатывать нечего (скрипт здесь Nginx не переключал)"
M_en[err_rb_missing]="file not found: %s";            M_ru[err_rb_missing]="файл не найден: %s"
M_en[ok_rb_record]="Config %s, backup %s, container %s"
M_ru[ok_rb_record]="Конфиг %s, резервная копия %s, контейнер %s"
M_en[info_rb_same]="%s already equals the backup %s; nothing to roll back"
M_ru[info_rb_same]="%s уже совпадает с резервной копией %s; откатывать нечего"
M_en[q_rb]="Restore %s from %s? [y/N] "
M_ru[q_rb]="Восстановить %s из %s? [y/N] "
M_en[err_rb_yes]="without a terminal the rollback needs --yes"
M_ru[err_rb_yes]="без терминала для отката нужен --yes"
M_en[ok_rb_restored]="%s restored from %s (in place)"
M_ru[ok_rb_restored]="%s восстановлен из %s (на месте)"
M_en[err_rb_test]="nginx -t FAILED after the restore (output above): the backup itself is not valid for the current Nginx. The file stays restored, Nginx was NOT reloaded. Fix it and run: docker exec %s nginx -t"
M_ru[err_rb_test]="nginx -t НЕ ПРОЙДЕН после восстановления (вывод выше): сама резервная копия не подходит текущему Nginx. Файл остаётся восстановленным, Nginx НЕ перезагружался. Исправьте и выполните: docker exec %s nginx -t"
M_en[err_rb_reload]="nginx -s reload failed after the restore (output above); check: docker exec %s nginx -s reload"
M_ru[err_rb_reload]="nginx -s reload не выполнен после восстановления (вывод выше); проверьте: docker exec %s nginx -s reload"
M_en[ok_rb_done]="Nginx reloaded with the config from before the script. The gateway was not stopped."
M_ru[ok_rb_done]="Nginx перезагружен с конфигом до запуска скрипта. Шлюз не останавливался."

M_en[err_upgrade_conflict]="--upgrade cannot be combined with %s"
M_ru[err_upgrade_conflict]="--upgrade нельзя сочетать с %s"
M_en[u_step_1]="1/4 Checking the installation";  M_ru[u_step_1]="1/4 Проверка установки"
M_en[u_step_2]="2/4 Downloading files";          M_ru[u_step_2]="2/4 Загрузка файлов"
M_en[u_step_3]="3/4 Backup and update";          M_ru[u_step_3]="3/4 Резервные копии и обновление"
M_en[u_step_4]="4/4 Done";                       M_ru[u_step_4]="4/4 Готово"
M_en[err_up_noinstall]="no installation found in %s (docker-compose.yml and .env are required); install first: sudo bash install.sh"
M_ru[err_up_noinstall]="в %s не найдена установка (нужны docker-compose.yml и .env); сначала установите: sudo bash install.sh"
M_en[ok_up_found]="Existing installation: %s"
M_ru[ok_up_found]="Найдена установка: %s"
M_en[ok_up_domain]="API domain (from .env): %s"
M_ru[ok_up_domain]="Домен API (из .env): %s"
M_en[ok_up_image]="Current image: %s"
M_ru[ok_up_image]="Текущий образ: %s"
M_en[dry_up_plan]="would upgrade %s (channel: %s%s): back up docker-compose.yml and .env, replace docker-compose.yml, change only GATEWAY_IMAGE in .env, append missing keys; nothing is started"
M_ru[dry_up_plan]="было бы обновлено %s (канал: %s%s): резервные копии docker-compose.yml и .env, замена docker-compose.yml, изменение только GATEWAY_IMAGE в .env, добавление недостающих ключей; ничего не запускается"
M_en[u_dev_target]="the upgrade would use the dev channel (testing only), image %s:dev"
M_ru[u_dev_target]="обновление пошло бы на канал dev (только тесты), образ %s:dev"
M_en[ok_up_target]="Target image: %s"
M_ru[ok_up_target]="Целевой образ: %s"
M_en[info_up_same]="Already on the target image (%s); nothing changed. Use --force to refresh the files anyway."
M_ru[info_up_same]="Уже установлен целевой образ (%s); ничего не изменено. Чтобы всё равно обновить файлы, используйте --force."
M_en[ok_up_backup]="Backup: %s"
M_ru[ok_up_backup]="Резервная копия: %s"
M_en[ok_up_compose]="docker-compose.yml replaced"
M_ru[ok_up_compose]="docker-compose.yml заменён"
M_en[ok_up_env]=".env: only GATEWAY_IMAGE changed, every other value kept"
M_ru[ok_up_env]=".env: изменён только GATEWAY_IMAGE, остальные значения сохранены"
M_en[ok_up_added]=".env: keys added with default values: %s"
M_ru[ok_up_added]=".env: добавлены ключи со значениями по умолчанию: %s"
M_en[warn_up_missing_secret]="%s is missing in .env and has no usable default; set it yourself (see .env.example)"
M_ru[warn_up_missing_secret]="%s отсутствует в .env и не имеет пригодного значения по умолчанию; задайте его сами (см. .env.example)"
M_en[err_up_config]="docker compose config failed in %s after the update; restore the backups (%s, %s) and check the new files"
M_ru[err_up_config]="docker compose config завершился ошибкой в %s после обновления; восстановите резервные копии (%s, %s) и проверьте новые файлы"
M_en[sum_up_head]="Upgraded in %s (nothing was started or restarted)."
M_ru[sum_up_head]="Обновлено в %s (ничего не запускалось и не перезапускалось)."
M_en[k_image]="  image:         ";                M_ru[k_image]="  образ:         "
M_en[k_backups]="  backups:       ";              M_ru[k_backups]="  копии:         "
M_en[k_added]="  added keys:    ";                M_ru[k_added]="  новые ключи:   "
M_en[k_domain_env]="  API domain:    ";            M_ru[k_domain_env]="  домен API:     "
M_en[u_none]="none";                             M_ru[u_none]="нет"
M_en[u_ns_pull]="Pull the new image and restart the stack (migrations are applied automatically at start; a rollback across a migration needs a PostgreSQL backup made before the upgrade):"
M_ru[u_ns_pull]="Скачайте новый образ и перезапустите стек (миграции применяются автоматически при запуске; откат через миграцию требует резервной копии PostgreSQL, сделанной до обновления):"
M_en[u_ns_check]="Check readiness:"
M_ru[u_ns_check]="Проверьте готовность:"
M_en[u_ns_rollback]="To roll back, restore the two backups and start again:"
M_ru[u_ns_rollback]="Для отката верните две резервные копии и запустите снова:"
M_en[u_ns_docs]="Details: docs/operate/upgrades.md"
M_ru[u_ns_docs]="Подробнее: docs/operate/upgrades.md"

default_lang() {
  case "${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}" in ru*) printf 'ru' ;; *) printf 'en' ;; esac
}

# Pre-scan: --lang, --no-color, --help and --yes matter before the real parsing (language prompt, colors).
LANG_SEL=""; NO_COLOR_FLAG=0; WANT_HELP=0; PRE_YES=0
prev=""
for a in "$@"; do
  case "$a" in
    --lang=*) LANG_SEL="${a#*=}" ;;
    --no-color) NO_COLOR_FLAG=1 ;;
    --help|-h) WANT_HELP=1 ;;
    --yes|-y) PRE_YES=1 ;;
  esac
  if [ "$prev" = --lang ]; then LANG_SEL="$a"; fi
  prev="$a"
done

# Colors only when the stream is a terminal, NO_COLOR is unset or empty, TERM is set and not dumb,
# and --no-color is absent. Stdout and stderr are decided separately.
O_B=""; O_C=""; O_G=""; O_R=""; O_M=""; O_0=""; E_B=""; E_Y=""; E_R=""; E_0=""
if [ "$NO_COLOR_FLAG" -eq 0 ] && [ -z "${NO_COLOR:-}" ] && [ -n "${TERM:-}" ] && [ "${TERM:-}" != dumb ]; then
  if [ -t 1 ]; then O_B=$'\033[1m'; O_C=$'\033[36m'; O_G=$'\033[32m'; O_R=$'\033[31m'; O_M=$'\033[1;35m'; O_0=$'\033[0m'; fi
  if [ -t 2 ]; then E_B=$'\033[1m'; E_Y=$'\033[33m'; E_R=$'\033[1;31m'; E_0=$'\033[0m'; fi
fi

msg() {
  local k="$1" f; shift
  if [ "$LANG_SEL" = ru ]; then f="${M_ru[$k]:-${M_en[$k]:-$k}}"; else f="${M_en[$k]:-$k}"; fi
  # shellcheck disable=SC2059
  printf -- "$f" "$@"
}
hb() { printf '%s%s%s' "$O_B" "$1" "$O_0"; }            # detected value (stdout)
info() { printf '%s%s%s\n' "$O_C" "$(msg "$@")" "$O_0"; }
ok() { if [ -n "$O_G" ]; then printf '%s✓%s %s\n' "$O_G" "$O_0" "$(msg "$@")"; else printf 'OK: %s\n' "$(msg "$@")"; fi; }
step() { printf '\n%s%s%s\n' "$O_B" "$(msg "$1")" "$O_0"; }
line() { printf '%s\n' "$*"; }
cmdl() { printf '      %s%s%s\n' "$O_M" "$1" "$O_0"; }    # highlighted command
prompt() { printf '%s%s%s' "$E_B" "$(msg "$@")" "$E_0" >&2; }
warn() { printf '%s%s%s%s\n' "$E_Y" "$(msg w_prefix)" "$(msg "$@")" "$E_0" >&2; }
die() { printf '%s%s%s%s\n' "$E_R" "$(msg e_prefix)" "$(msg "$@")" "$E_0" >&2; exit 1; }

if [ -n "$LANG_SEL" ] && [ "$LANG_SEL" != ru ] && [ "$LANG_SEL" != en ]; then
  printf '%sERROR: --lang must be ru or en / --lang должен быть ru или en%s\n' "$E_R" "$E_0" >&2
  exit 1
fi
if [ -z "$LANG_SEL" ]; then
  LANG_SEL="$(default_lang)"
  if [ "$WANT_HELP" -eq 0 ] && [ "$PRE_YES" -eq 0 ] && [ -t 0 ]; then
    dflt=1; [ "$LANG_SEL" = ru ] || dflt=2
    printf '%sЯзык / Language:%s\n  1) Русский\n  2) English\n' "$E_B" "$E_0" >&2
    printf '%sВыбор / Choose [%s]: %s' "$E_B" "$dflt" "$E_0" >&2
    read -r ans || ans=""
    case "$ans" in 1|ru|RU) LANG_SEL=ru ;; 2|en|EN) LANG_SEL=en ;; esac
  fi
fi

usage() {
  if [ "$LANG_SEL" = ru ]; then
    cat <<'USAGE'
Использование: sudo bash install.sh [параметры]
               sudo bash install.sh --upgrade [--version X.Y.Z] [--channel release|dev] [--dir PATH]
               sudo bash install.sh --switch-nginx [--dir PATH]
               sudo bash install.sh --rollback-nginx [--dir PATH]

Устанавливает шлюз как Docker Compose-стек. Запускает его и переключает Nginx Remnawave только
после явного подтверждения.
Без параметров скрипт спрашивает домен API управления, остальное определяет сам.

  --api-domain DOMAIN   домен API управления (спрашивается, если не указан)
  --dir PATH            каталог установки (по умолчанию /opt/subscription-gateway)
  --channel release|dev release (по умолчанию; при отсутствии релиза переход на dev) или dev (только тесты)
  --version X.Y.Z       конкретный релиз
  --remnawave-dir PATH  каталог Remnawave (по умолчанию /opt/remnawave, если там есть .env)
  --fail-closed         FAIL_OPEN_ENABLED=false (по умолчанию true)
  --force               переустановка в существующий каталог (compose-файл перезаписывается, .env сохраняется)
  --dry-run             показать, что было бы сделано, ничего не записывать
  --issue-cert          выпустить сертификат Let's Encrypt для домена, если не найден, без вопроса
                        (один домен, HTTP-01 через certbot; certbot должен быть установлен)
  --no-issue-cert       никогда не предлагать выпуск сертификата
  --email ADDRESS       e-mail для certbot (спрашивается, если не указан)
  --webroot PATH        выпуск через certbot --webroot (ваш Nginx должен отдавать /.well-known/acme-challenge/ из PATH);
                        по умолчанию --standalone, нужен свободный TCP-порт 80
  --staging             тестовый CA Let's Encrypt (сертификат не доверенный)
  --lang ru|en          язык вывода (по умолчанию выбор при старте в терминале, иначе по локали)
  --no-color            без цветов (NO_COLOR тоже учитывается; вне терминала цветов нет никогда)
  --yes                 без вопросов: значения по умолчанию, ошибка, если не указан домен
  --upgrade             обновить существующую установку: резервные копии docker-compose.yml и .env, новый
                        docker-compose.yml, в .env меняется только GATEWAY_IMAGE и добавляются недостающие
                        ключи; ничего не запускает и не перезапускает. Домен не спрашивается. Канал dev только
                        явно (--channel dev), автоматического перехода на dev нет. Если образ уже целевой, ничего
                        не меняется (кроме --force). Несовместим с --api-domain, --issue-cert, --fail-closed
  --switch-nginx        переключить Nginx Remnawave на шлюз (только вариант upstream json): без терминала
                        только с этим флагом; в существующей установке без --api-domain выполняет только
                        этот шаг. Сначала резервная копия, затем замена конфига, nginx -t (при ошибке оригинал
                        возвращается), перезагрузка Nginx
  --no-switch-nginx     не спрашивать о переключении Nginx (изменения только подготавливаются)
  --rollback-nginx      вернуть конфиг Nginx Remnawave, который был до первого переключения скриптом
                        (без терминала только с --yes); шлюз не останавливается
  --help                этот текст
USAGE
  else
    cat <<'USAGE'
Usage: sudo bash install.sh [options]
       sudo bash install.sh --upgrade [--version X.Y.Z] [--channel release|dev] [--dir PATH]
       sudo bash install.sh --switch-nginx [--dir PATH]
       sudo bash install.sh --rollback-nginx [--dir PATH]

Installs the gateway as a Docker Compose stack. Starts it and switches the Remnawave Nginx only
after an explicit confirmation.
With no options the script asks for the management API domain and detects the rest.

  --api-domain DOMAIN   management API domain (asked if missing)
  --dir PATH            install directory (default /opt/subscription-gateway)
  --channel release|dev release (default; falls back to dev if no release exists) or dev (testing only)
  --version X.Y.Z       pin a specific release
  --remnawave-dir PATH  Remnawave directory (default: /opt/remnawave if it has .env)
  --fail-closed         FAIL_OPEN_ENABLED=false (default: true)
  --force               reinstall into an existing directory (compose file is overwritten, .env is kept)
  --dry-run             print what would be done, write nothing
  --issue-cert          issue a Let's Encrypt certificate for the domain if none is found, without asking
                        (single domain, HTTP-01 via certbot; needs certbot installed)
  --no-issue-cert       never offer to issue a certificate
  --email ADDRESS       contact e-mail for certbot (asked if missing)
  --webroot PATH        issue with certbot --webroot (your Nginx must serve /.well-known/acme-challenge/ from PATH);
                        default is --standalone, which needs a free TCP port 80
  --staging             use the Let's Encrypt staging CA (testing, certificate is not trusted)
  --lang ru|en          output language (default: asked at start on a terminal, otherwise from the locale)
  --no-color            plain output (NO_COLOR is respected too; there are never colors outside a terminal)
  --yes                 never prompt: use detected defaults, fail if the domain is missing
  --upgrade             upgrade an existing installation: back up docker-compose.yml and .env, replace
                        docker-compose.yml, change only GATEWAY_IMAGE in .env and append missing keys; never
                        starts or restarts anything. Does not ask for the domain. The dev channel only with an
                        explicit --channel dev (no automatic fallback). If the image is already the target,
                        nothing changes (unless --force). Cannot be combined with --api-domain, --issue-cert, --fail-closed
  --switch-nginx        switch the Remnawave Nginx to the gateway (only the upstream json setup): required
                        without a terminal; on an existing installation without --api-domain runs only this
                        step. Backup first, then the config is replaced, nginx -t (the original is restored
                        on failure), Nginx reload
  --no-switch-nginx     do not ask about switching Nginx (the change is only prepared)
  --rollback-nginx      restore the Remnawave Nginx config from before the first switch by this script
                        (needs --yes without a terminal); the gateway is not stopped
  --help                this text
USAGE
  fi
}

while [ $# -gt 0 ]; do
  opt="$1"; val=""
  case "$opt" in
    --*=*) val="${opt#*=}"; opt="${opt%%=*}"; shift ;;
    --dir|--api-domain|--channel|--version|--remnawave-dir|--email|--webroot|--lang)
      [ $# -ge 2 ] || die err_needs_value "$opt"
      val="$2"; shift 2 ;;
    *) shift ;;
  esac
  case "$opt" in
    --dir) DIR="$val" ;;
    --api-domain) API_DOMAIN="$val" ;;
    --channel) CHANNEL="$val" ;;
    --version) VERSION="$val" ;;
    --remnawave-dir) REMNAWAVE_DIR="$val" ;;
    --fail-closed) FAIL_CLOSED=1 ;;
    --force) FORCE=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --issue-cert) ISSUE_CERT=1 ;;
    --no-issue-cert) NO_ISSUE=1 ;;
    --email) EMAIL="$val" ;;
    --webroot) WEBROOT="$val" ;;
    --staging) STAGING=1 ;;
    --upgrade) UPGRADE=1 ;;
    --switch-nginx) SWITCH_NGINX=1 ;;
    --no-switch-nginx) NO_SWITCH_NGINX=1 ;;
    --rollback-nginx) ROLLBACK_NGINX=1 ;;
    --lang|--no-color) ;;   # handled before the loop
    --yes|-y) YES=1 ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; die err_unknown_opt "$opt" ;;
  esac
done

INTERACTIVE=0
if [ "$YES" -eq 0 ] && [ -t 0 ]; then INTERACTIVE=1; fi

# ---------------------------------------------------------------- validation
valid_domain() {
  local d="$1"
  [ "${#d}" -le 253 ] || return 1
  [[ "$d" =~ ^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])?$ ]]
}

case "$CHANNEL" in ""|release|dev) ;; *) die err_channel ;; esac
if [ -n "$VERSION" ]; then
  [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die err_version
  [ "$CHANNEL" != dev ] || die err_version_dev
  CHANNEL=release
fi
EXPLICIT_CHANNEL="$CHANNEL"
[ -n "$CHANNEL" ] || CHANNEL=release
case "$DIR" in /*) ;; *) die err_dir_abs ;; esac
[[ "$DIR" =~ ^/[A-Za-z0-9._/+@-]+$ ]] || die err_dir_chars

[ "$ISSUE_CERT" -eq 0 ] || [ "$NO_ISSUE" -eq 0 ] || die err_issue_excl
[ -z "$EMAIL" ] || [[ "$EMAIL" =~ ^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$ ]] || die err_email
[ -z "$WEBROOT" ] || [[ "$WEBROOT" =~ ^/[A-Za-z0-9._/+@-]+$ ]] || die err_webroot

if [ "$UPGRADE" -eq 1 ]; then
  [ -z "$API_DOMAIN" ] || die err_upgrade_conflict --api-domain
  [ "$ISSUE_CERT" -eq 0 ] || die err_upgrade_conflict --issue-cert
  [ "$FAIL_CLOSED" -eq 0 ] || die err_upgrade_conflict --fail-closed
  [ "$SWITCH_NGINX" -eq 0 ] || die err_upgrade_conflict --switch-nginx
  [ "$ROLLBACK_NGINX" -eq 0 ] || die err_upgrade_conflict --rollback-nginx
fi
[ "$SWITCH_NGINX" -eq 0 ] || [ "$NO_SWITCH_NGINX" -eq 0 ] || die err_conflict --switch-nginx --no-switch-nginx
if [ "$ROLLBACK_NGINX" -eq 1 ]; then
  [ "$SWITCH_NGINX" -eq 0 ] || die err_conflict --rollback-nginx --switch-nginx
  [ "$NO_SWITCH_NGINX" -eq 0 ] || die err_conflict --rollback-nginx --no-switch-nginx
  [ "$ISSUE_CERT" -eq 0 ] || die err_conflict --rollback-nginx --issue-cert
  [ -z "$API_DOMAIN" ] || die err_conflict --rollback-nginx --api-domain
fi
# --switch-nginx without --api-domain on an existing installation: only the Nginx step.
if [ "$SWITCH_NGINX" -eq 1 ] && [ -z "$API_DOMAIN" ] && [ "$FORCE" -eq 0 ] && [ -f "$DIR/docker-compose.yml" ] && [ -f "$DIR/.env" ]; then
  SWITCH_ONLY=1
fi
if [ "$ROLLBACK_NGINX" -eq 1 ] || [ "$SWITCH_ONLY" -eq 1 ]; then
  command -v docker >/dev/null 2>&1 || die err_tool docker
fi

# -------------------------------------------------------------- download helpers
raw_base="https://raw.githubusercontent.com/${REPO}/dev/deploy"
if [ -n "$VERSION" ]; then
  rel_base="https://github.com/${REPO}/releases/download/v${VERSION}"
else
  rel_base="https://github.com/${REPO}/releases/latest/download"
fi

fetch() { curl -fsSL --proto '=https' --tlsv1.2 --retry 2 --connect-timeout 10 -o "$2" "$1"; }

get_release() {
  fetch "$rel_base/docker-compose.yml" "$TMP/docker-compose.yml" &&
  fetch "$rel_base/.env.example" "$TMP/.env.example" &&
  fetch "$rel_base/SHA256SUMS" "$TMP/SHA256SUMS"
}

verify_release() {
  local f
  for f in docker-compose.yml .env.example; do
    grep -Eq "^[0-9a-f]{64} [ *]${f//./\\.}\$" "$TMP/SHA256SUMS" || die err_sums_list "$f"
  done
  (cd "$TMP" && sha256sum --ignore-missing -c SHA256SUMS >/dev/null) || die err_checksum
  if grep -q '^GATEWAY_IMAGE=.*:VERSION$' "$TMP/.env.example"; then die err_unpinned; fi
}

get_dev() {
  warn warn_dev
  fetch "$raw_base/docker-compose.yml" "$TMP/docker-compose.yml" || die err_dl "$raw_base/docker-compose.yml"
  fetch "$raw_base/.env.example" "$TMP/.env.example" || die err_dl "$raw_base/.env.example"
}

kv() { printf '%s%s\n' "$(msg "$1")" "$(hb "$2")"; }
env_get() { grep -m1 "^$2=" "$1" 2>/dev/null | cut -d= -f2- || true; } # file key

set_env() { # file key value: value goes through the environment, never through sed/shell
  local f="$1" t
  t="$(mktemp "$f.XXXXXX")"
  K="$2" V="$3" awk 'BEGIN { k = ENVIRON["K"]; v = ENVIRON["V"]; d = 0 }
    !d && index($0, k "=") == 1 { print k "=" v; d = 1; next }
    { print }
    END { if (!d) print k "=" v }' "$f" >"$t"
  mv "$t" "$f"
}

# ------------------------------------------------------------- shared helpers
if [ -z "$REMNAWAVE_DIR" ] && [ -f /opt/remnawave/.env ]; then REMNAWAVE_DIR=/opt/remnawave; fi

# choose KEY [args...] -- item...: sets CHOICE to the 1-based index; Enter or non-interactive picks 1.
CHOICE=1
choose() {
  local title=() i n ans
  while [ $# -gt 0 ] && [ "$1" != -- ]; do title+=("$1"); shift; done
  shift
  CHOICE=1
  [ "$INTERACTIVE" -eq 1 ] || return 0
  printf '%s%s%s\n' "$E_B" "$(msg "${title[@]}")" "$E_0" >&2
  i=1; for n in "$@"; do printf '  %d) %s\n' "$i" "$n" >&2; i=$((i + 1)); done
  prompt p_choose
  read -r ans || ans=""
  if [[ "$ans" =~ ^[0-9]+$ ]] && [ "$ans" -ge 1 ] && [ "$ans" -le "$#" ]; then CHOICE="$ans"; fi
  return 0
}

# ask KEY default(y|n) [args...]: returns 0 for yes. Non-interactive: the default.
# Yes: y/yes/д/да, no: n/no/н/нет, in any letter case; anything else gives the default.
ask() {
  local key="$1" def="$2" ans; shift 2
  [ "$INTERACTIVE" -eq 1 ] || { [ "$def" = y ]; return; }
  prompt "$key" "$@"
  read -r ans || ans=""
  case "${ans,,}" in
    y|yes|д|да|Д|ДА|Да) return 0 ;;
    n|no|н|нет|Н|НЕТ|Нет) return 1 ;;
    *) [ "$def" = y ] ;;
  esac
}

# ------------------------------------------------- certificate discovery (read-only)
host_matches() { # host san  (RFC 6125: wildcard only as the whole left-most label, one label)
  local host="$1" san="${2,,}" suffix label
  [ "$host" = "$san" ] && return 0
  [[ "$san" == \*.* ]] || return 1
  suffix="${san#\*}"                      # .example.com
  [[ "${suffix#.}" == *.* ]] || return 1  # refuse *.tld
  [[ "$host" == *"$suffix" ]] || return 1
  label="${host%"$suffix"}"
  [ -n "$label" ] && [[ "$label" != *.* ]]
}

CANDS=()   # name SEP sans SEP epoch SEP cert SEP key
declare -A SEEN=()

add_cand() { # name sans epoch cert key
  local real
  real="$(readlink -f "$4" 2>/dev/null || printf '%s' "$4")"
  [ -z "${SEEN[$real]:-}" ] || return 0
  SEEN[$real]=1
  CANDS+=("$1$SEP$2$SEP$3$SEP$4$SEP$5")
}

CERT_NAME=""; CERT_SANS=""; CERT_EXPIRY=""; CERT_PATH=""; KEY_PATH=""

discover_certs() {
  local now name sans expiry cert key epoch scan_globs f out end c s n labels=() safe_path
  now="$(date +%s)"
  if command -v certbot >/dev/null 2>&1; then
    while IFS=$'\t' read -r name sans expiry cert key; do
      [ -n "$cert" ] || continue
      case "$expiry" in *EXPIRED*) continue ;; esac
      epoch="$(date -d "${expiry%% (*}" +%s 2>/dev/null || echo 0)"
      add_cand "$name" "$sans" "$epoch" "$cert" "$key"
    done < <(certbot certificates 2>/dev/null | awk '
      /Certificate Name:/ { n=$0; sub(/.*Certificate Name: */,"",n) }
      /Domains:/ { d=$0; sub(/.*Domains: */,"",d) }
      /Expiry Date:/ { e=$0; sub(/.*Expiry Date: */,"",e) }
      /Certificate Path:/ { c=$0; sub(/.*Certificate Path: */,"",c) }
      /Private Key Path:/ { k=$0; sub(/.*Private Key Path: */,"",k); printf "%s\t%s\t%s\t%s\t%s\n", n, d, e, c, k }
    ' || true)
  fi

  scan_globs="${GATEWAY_INSTALL_CERT_GLOBS:-/etc/letsencrypt/live/*/fullchain.pem}"
  if [ -z "${GATEWAY_INSTALL_CERT_GLOBS:-}" ] && [ -n "$REMNAWAVE_DIR" ]; then
    scan_globs="$scan_globs $REMNAWAVE_DIR/*/fullchain.pem $REMNAWAVE_DIR/certs/*/fullchain.pem $REMNAWAVE_DIR/ssl/*/fullchain.pem"
  fi
  # Unquoted on purpose: the globs must expand.
  # shellcheck disable=SC2086
  for f in $scan_globs; do
    [ -r "$f" ] || continue
    key="$(dirname "$f")/privkey.pem"
    [ -e "$key" ] || continue
    out="$(openssl x509 -in "$f" -noout -ext subjectAltName -enddate 2>/dev/null)" || continue
    sans="$(printf '%s\n' "$out" | grep -o 'DNS:[^, ]*' | sed 's/^DNS://' | tr '\n' ' ' | sed 's/ $//' || true)"
    end="$(printf '%s\n' "$out" | sed -n 's/^notAfter=//p')"
    epoch="$(date -d "$end" +%s 2>/dev/null || echo 0)"
    [ -n "$sans" ] || continue
    add_cand "$(basename "$(dirname "$f")")" "$sans" "$epoch" "$f" "$key"
  done

  MATCHES=()
  for c in "${CANDS[@]}"; do
    IFS="$SEP" read -r _n sans epoch _c _k <<<"$c"
    [ "$epoch" -gt "$now" ] || continue
    for s in $sans; do
      if host_matches "$API_DOMAIN" "$s"; then MATCHES+=("$c"); break; fi
    done
  done

  if [ "${#MATCHES[@]}" -gt 0 ]; then
    mapfile -t MATCHES < <(printf '%s\n' "${MATCHES[@]}" | sort -t "$SEP" -k3,3nr)
    for c in "${MATCHES[@]}"; do
      IFS="$SEP" read -r n sans epoch _c _k <<<"$c"
      labels+=("$(msg cert_label "$n" "$sans" "$(date -u -d "@$epoch" +%Y-%m-%d)")")
    done
    if [ "${#MATCHES[@]}" -gt 1 ]; then
      choose choose_cert "$API_DOMAIN" -- "${labels[@]}"
    else
      CHOICE=1
    fi
    IFS="$SEP" read -r CERT_NAME CERT_SANS epoch CERT_PATH KEY_PATH <<<"${MATCHES[$((CHOICE - 1))]}"
    CERT_EXPIRY="$(date -u -d "@$epoch" +%Y-%m-%d)"
    safe_path='^/[A-Za-z0-9._/+@-]+$'
    if ! [[ "$CERT_PATH" =~ $safe_path && "$KEY_PATH" =~ $safe_path ]]; then
      warn warn_cert_paths
      CERT_NAME=""; CERT_PATH=""; KEY_PATH=""
    fi
  fi
  return 0
}

cert_summary() {
  if [ -n "$CERT_NAME" ]; then
    msg cs_found "$CERT_NAME" "$CERT_SANS" "$CERT_EXPIRY" "$CERT_PATH"
    if [ "$CERT_ISSUED" -eq 1 ]; then msg cs_issued; fi
  else
    msg cs_none
  fi
}

# --------------------------------------------- Remnawave Nginx (the `upstream json` variant)
# Only one structure is automated: `upstream json { server 127.0.0.1:3010; }` and a subscription
# server whose `location /` has `proxy_pass http://json;`. Anything else is left alone.
# The original is read-only until the user confirms; then: backup first, in-place write (same
# inode, a bind-mounted single file breaks on rename), nginx -t, automatic restore on failure.
GW_MARK="# remnawave-subscription-gateway:"
NGX_FILE=""; NGX_CONTAINER=""; NGX_NETMODE=""; NGX_MOUNTS=""
NGX_STATE=""        # none ambiguous network unrecognized applied prepared switched
NGX_REASON=""; NGX_SUB_DOMAIN=""; NGX_API=""; NGX_BACKUP=""
NGX_PREP="$DIR/nginx/remnawave-nginx.conf.gateway"
NGX_DIFF="$DIR/nginx/remnawave-nginx.diff"
NGX_RECORD="$DIR/.nginx-backup"
READY_WAIT="${GATEWAY_INSTALL_READY_WAIT:-60}"

read -r -d '' NGX_AWK <<'AWK' || true
function bare(s) { gsub(/"[^"]*"/, "", s); gsub(/'[^']*'/, "", s); sub(/#.*/, "", s); return s }
function ind(s) { match(s, /^[ \t]*/); return substr(s, 1, RLENGTH) }
function arg(s) { sub(/^[ \t]*[a-z_0-9]+[ \t]+/, "", s); sub(/;[ \t]*$/, "", s); gsub(/["']/, "", s); return s }
function fail(why) { print why > "/dev/stderr"; exit 2 }
function ups(pi) {
  if (FO) print pi MARK " the gateway first, Subscription Page as backup (fail-open)"
  else print pi MARK " the gateway only, no fallback to Subscription Page (fail-closed)"
  print pi "server 127.0.0.1:3020 max_fails=1 fail_timeout=5s;"
  if (FO) print pi "server 127.0.0.1:3010 backup;"
  print pi "keepalive 32;"
}
function loc(pi) {
  print pi MARK " gateway responses reach the client unchanged (no error_page @redirect)"
  print pi "proxy_connect_timeout 1s;"
  print pi "proxy_read_timeout 15s;"
  if (FO) { print pi "proxy_next_upstream error timeout;"; print pi "proxy_next_upstream_tries 2;" }
  else print pi "proxy_next_upstream off;"
  print pi "proxy_intercept_errors off;"
}
function add(s) { B[++nb] = s }
{ L[++n] = $0 }
END {
  FO = ENVIRON["GW_FAILOPEN"] == "1"; API = ENVIRON["GW_API"]; CERT = ENVIRON["GW_CERT"]; KEY = ENVIRON["GW_KEY"]
  MARK = ENVIRON["GW_MARK"]; META = ENVIRON["GW_META"]
  depth = 0
  for (i = 1; i <= n; i++) {
    D[i] = depth; b = bare(L[i]); t = b; o = gsub(/\{/, "", t); t = b; c = gsub(/\}/, "", t)
    depth += o - c; A[i] = depth
    if (depth < 0) fail("unbalanced braces")
  }
  if (depth != 0) fail("unbalanced braces")

  nu = 0
  for (i = 1; i <= n; i++) if (bare(L[i]) ~ /^[ \t]*upstream[ \t]+json[ \t]*\{/) { nu++; u = i }
  if (nu != 1) fail("upstream json found " nu " times, expected 1")
  if (D[u] != 0) fail("upstream json is not at the top level")
  if (L[u] ~ /^[ \t]*upstream[ \t]+json[ \t]*\{[ \t]*server[ \t]+127\.0\.0\.1:3010;[ \t]*\}[ \t]*$/) { uf = 1; unit = "    " }
  else if (L[u] ~ /^[ \t]*upstream[ \t]+json[ \t]*\{[ \t]*$/ && L[u + 1] ~ /^[ \t]*server[ \t]+127\.0\.0\.1:3010;[ \t]*$/ && L[u + 2] ~ /^[ \t]*\}[ \t]*$/) { uf = 2; unit = ind(L[u + 1]) }
  else fail("upstream json is not exactly { server 127.0.0.1:3010; }")
  if (unit == "") unit = "    "

  np = 0; nj = 0
  for (i = 1; i <= n; i++) {
    if (bare(L[i]) ~ /http:\/\/json([^A-Za-z0-9_.-]|$)/) nj++
    if (L[i] ~ /^[ \t]*proxy_pass[ \t]+http:\/\/json;[ \t]*$/) { np++; p = i }
  }
  if (np != 1 || nj != 1) fail("proxy_pass http://json found " nj " times, expected 1")
  for (j = p - 1; j >= 1 && D[j] >= D[p]; j--) ;
  if (j < 1 || D[j] != 1 || L[j] !~ /^[ \t]*location[ \t]+\/[ \t]*\{[ \t]*$/) fail("proxy_pass http://json is not directly in a location / of a top-level server")
  for (k = j + 1; k <= n && A[k] >= D[p]; k++) ;
  if (bare(L[k]) !~ /^[ \t]*\}[ \t]*$/) fail("location / does not end on its own line")
  for (s = j - 1; s >= 1 && D[s] >= D[j]; s--) ;
  if (s < 1 || D[s] != 0 || L[s] !~ /^[ \t]*server[ \t]*\{[ \t]*$/) fail("location / is not in a top-level server block")
  for (e = s + 1; e <= n && A[e] >= 1; e++) ;

  nr = 0; ni = 0; nia = 0; ne = 0; nx = 0
  for (i = j + 1; i < k; i++) {
    if (A[i] > D[p] || D[i] > D[p]) fail("nested block inside location /")
    if (L[i] ~ /^[ \t]*proxy_read_timeout[ \t]+[^ \t;]+;[ \t]*$/) { nr++; r = i }
    if (L[i] ~ /^[ \t]*proxy_intercept_errors[ \t]+on;[ \t]*$/) { ni++; ie = i }
    if (L[i] ~ /^[ \t]*proxy_intercept_errors[ \t;]/) nia++
    if (L[i] ~ /^[ \t]*error_page[ \t][^;]*@redirect;[ \t]*$/) { ne++; ep = i }
    if (L[i] ~ /^[ \t]*proxy_(connect_timeout|next_upstream|next_upstream_tries|next_upstream_timeout)[ \t;]/) nx++
  }
  if (nr != 1) fail("proxy_read_timeout in location / found " nr " times, expected 1")
  if (ni != 1 || nia != 1) fail("proxy_intercept_errors on in location / found " nia " times, expected 1")
  if (ne != 1) fail("error_page ... @redirect in location / found " ne " times, expected 1")
  if (nx != 0) fail("location / already sets proxy_connect_timeout or proxy_next_upstream")

  nl = 0; nc = 0; nk = 0; ns = 0; h2 = ""; sub_dom = ""
  for (i = s + 1; i < e; i++) {
    if (D[i] != 1) continue
    if (L[i] ~ /^[ \t]*server_name[ \t]/ && sub_dom == "") { sub_dom = arg(L[i]); sub(/[ \t].*/, "", sub_dom) }
    if (L[i] ~ /^[ \t]*listen[ \t]/) LS[++nl] = L[i]
    if (L[i] ~ /^[ \t]*http2[ \t]/) h2 = L[i]
    if (L[i] ~ /^[ \t]*ssl_certificate[ \t]/) { nc++; sc = arg(L[i]) }
    if (L[i] ~ /^[ \t]*ssl_certificate_key[ \t]/) { nk++; sk = arg(L[i]) }
    if (L[i] ~ /^[ \t]*ssl_(certificate|certificate_key|trusted_certificate)[ \t]/) SL[++ns] = L[i]
  }

  api = "nodomain"
  if (API != "") {
    api = "added"
    for (i = 1; i <= n; i++) {
      if (L[i] !~ /^[ \t]*server_name[ \t]/) continue
      t = arg(L[i]); m = split(t, W, /[ \t]+/)
      for (w = 1; w <= m; w++) if (W[w] == API) api = "exists"
    }
    if (api == "added" && CERT == "") api = "nocert"
    if (api == "added" && nl == 0) api = "nolisten"
  }
  reuse = (nc == 1 && nk == 1 && sc == CERT && sk == KEY)
  ins = 0
  if (api == "added") {
    for (i = 1; i <= n && !ins; i++) {
      if (D[i] != 1 || bare(L[i]) !~ /^[ \t]*listen[ \t][^;]*default_server/) continue
      for (q = i - 1; q >= 1 && D[q] >= 1; q--) ;
      if (q >= 1 && L[q] ~ /^[ \t]*server[ \t]*\{[ \t]*$/) ins = q
    }
    add(MARK " management API, only /api/v1/ to 127.0.0.1:3021")
    add("server {")
    add(unit "server_name " API ";")
    for (i = 1; i <= nl; i++) { t = LS[i]; gsub(/[ \t]+default_server/, "", t); add(t) }
    if (h2 != "") add(h2)
    add("")
    if (reuse) for (i = 1; i <= ns; i++) add(SL[i])
    else { add(unit "ssl_certificate \"" CERT "\";"); add(unit "ssl_certificate_key \"" KEY "\";") }
    add("")
    add(unit "client_max_body_size 256k;")
    add("")
    add(unit "location /api/v1/ {")
    add(unit unit "proxy_pass http://127.0.0.1:3021;")
    add(unit unit "proxy_http_version 1.1;")
    add(unit unit "proxy_set_header Host $host;")
    add(unit unit "proxy_set_header Connection \"\";")
    add(unit unit "proxy_set_header X-Real-IP $remote_addr;")
    add(unit unit "proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;")
    add(unit unit "proxy_set_header X-Forwarded-Proto $scheme;")
    add(unit unit "proxy_connect_timeout 2s;")
    add(unit unit "proxy_read_timeout 10s;")
    add(unit unit "proxy_intercept_errors off;")
    add(unit unit "proxy_next_upstream off;")
    add(unit "}")
    add("")
    add(unit "location / {")
    add(unit unit "return 404;")
    add(unit "}")
    add("}")
  }

  for (i = 1; i <= n; i++) {
    if (ins && i == ins) { for (q = 1; q <= nb; q++) print B[q]; print "" }
    if (i == u && uf == 1) { pi = ind(L[i]); print pi "upstream json {"; ups(pi unit); print pi "}"; continue }
    if (uf == 2 && i == u + 1) { ups(ind(L[i])); continue }
    if (i == ie || i == ep) continue
    if (i == r) { loc(ind(L[i])); continue }
    print L[i]
  }
  if (api == "added" && !ins) { print ""; for (q = 1; q <= nb; q++) print B[q] }
  print "SUB_DOMAIN=" sub_dom > META
  print "API=" api > META
}
AWK

ngx_mounts() { # container -> "source<TAB>destination" lines
  docker inspect --format '{{range .Mounts}}{{.Source}}{{"\t"}}{{.Destination}}{{"\n"}}{{end}}' "$1" 2>/dev/null || true
}

to_container() { # host path -> the same file inside the Nginx container (empty when not mounted)
  local p="$1" src dst cand best="" len=-1
  while IFS=$'\t' read -r src dst; do
    [ -n "$src" ] && [ -n "$dst" ] || continue
    if [ "$p" = "$src" ]; then cand="$dst"
    elif [[ "$p" == "${src%/}/"* ]]; then cand="${dst%/}/${p#"${src%/}/"}"
    else continue; fi
    if [ "${#src}" -gt "$len" ]; then best="$cand"; len="${#src}"; fi
  done <<<"$NGX_MOUNTS"
  printf '%s' "$best"
}

map_path() { # host path -> container path: as given, then with the directory resolved
  local m
  m="$(to_container "$1")"
  if [ -z "$m" ]; then m="$(to_container "$(readlink -f "$(dirname "$1")" 2>/dev/null)/$(basename "$1")")"; fi
  printf '%s' "$m"
}

find_nginx() { # sets NGX_FILE, NGX_CONTAINER, NGX_NETMODE, NGX_MOUNTS or NGX_STATE
  local names=() cands=() picks=() labels=() c x src dst
  mapfile -t names < <(docker ps --format '{{.Names}}' 2>/dev/null | grep -i nginx || true)
  for c in "${names[@]}"; do
    [[ "$c" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || continue
    while IFS=$'\t' read -r src dst; do
      case "$dst" in /etc/nginx/nginx.conf|/etc/nginx/conf.d/*.conf) ;; *) continue ;; esac
      [ -f "$src" ] && cands+=("$c$SEP$src")
    done < <(ngx_mounts "$c")
  done
  for x in "${cands[@]}"; do
    if grep -Eq '^[[:space:]]*upstream[[:space:]]+json[[:space:]]*[{]' "${x#*"$SEP"}" 2>/dev/null; then picks+=("$x"); fi
  done
  [ "${#picks[@]}" -gt 0 ] || picks=("${cands[@]}")
  if [ "${#picks[@]}" -gt 1 ]; then
    [ "$INTERACTIVE" -eq 1 ] || { NGX_STATE=ambiguous; return 0; }
    for x in "${picks[@]}"; do labels+=("${x#*"$SEP"} (${x%%"$SEP"*})"); done
    choose choose_ngx -- "${labels[@]}"
    x="${picks[$((CHOICE - 1))]}"
  elif [ "${#picks[@]}" -eq 1 ]; then
    x="${picks[0]}"
  else
    # Fallback: <remnawave-dir>/nginx.conf, usable only if exactly one Nginx container mounts it.
    if [ -z "$REMNAWAVE_DIR" ] || [ ! -f "$REMNAWAVE_DIR/nginx.conf" ]; then NGX_STATE=none; return 0; fi
    NGX_FILE="$REMNAWAVE_DIR/nginx.conf"
    for c in "${names[@]}"; do
      NGX_MOUNTS="$(ngx_mounts "$c")"
      if [ -n "$(map_path "$NGX_FILE")" ]; then
        if [ -n "$NGX_CONTAINER" ]; then NGX_CONTAINER=""; break; fi
        NGX_CONTAINER="$c"
      fi
    done
    [ -n "$NGX_CONTAINER" ] || NGX_MOUNTS=""
    if [ -n "$NGX_CONTAINER" ]; then NGX_MOUNTS="$(ngx_mounts "$NGX_CONTAINER")"; fi
  fi
  if [ -z "$NGX_FILE" ]; then
    NGX_CONTAINER="${x%%"$SEP"*}"; NGX_FILE="${x#*"$SEP"}"
    NGX_MOUNTS="$(ngx_mounts "$NGX_CONTAINER")"
  fi
  if [ -n "$NGX_CONTAINER" ]; then
    NGX_NETMODE="$(docker inspect --format '{{.HostConfig.NetworkMode}}' "$NGX_CONTAINER" 2>/dev/null || true)"
    ok ok_ngx_found "$(hb "$NGX_FILE")" "$(hb "$NGX_CONTAINER")" "$(hb "${NGX_NETMODE:-?}")"
    if [ "$NGX_NETMODE" != host ]; then NGX_STATE=network; fi
  else
    ok ok_ngx_found_nc "$(hb "$NGX_FILE")"
  fi
  return 0
}

ngx_failopen() { # 1 unless FAIL_OPEN_ENABLED=false (from .env, or --fail-closed before .env exists)
  local v
  if [ -f "$DIR/.env" ]; then v="$(env_get "$DIR/.env" FAIL_OPEN_ENABLED)"
  elif [ "$FAIL_CLOSED" -eq 1 ]; then v=false; else v=true; fi
  if [ "$v" = false ]; then echo 0; else echo 1; fi
}

# ngx_prepare DEST-DIR: transformed file and diff into DEST-DIR; the original is only read.
ngx_prepare() {
  local dest="$1" ccert="" ckey="" err rc safe='^/[A-Za-z0-9._/+@-]+$'
  [ -r "$NGX_FILE" ] || { NGX_STATE=none; return 1; }
  if grep -qF "$GW_MARK" "$NGX_FILE"; then NGX_STATE=applied; return 1; fi
  command -v diff >/dev/null 2>&1 || { NGX_STATE=unrecognized; NGX_REASON="diff not found"; return 1; }
  cp "$NGX_FILE" "$TMP/ngx.orig"
  if [ -n "$API_DOMAIN" ] && [ -n "$CERT_PATH" ] && [ -n "$KEY_PATH" ]; then
    ccert="$(map_path "$CERT_PATH")"; ckey="$(map_path "$KEY_PATH")"
    if [ -z "$ccert" ] || [ -z "$ckey" ] || ! [[ "$ccert" =~ $safe && "$ckey" =~ $safe ]]; then
      warn warn_ngx_api_unmapped "$CERT_PATH" "${NGX_CONTAINER:-nginx}"
      ccert=""; ckey=""
    fi
  fi
  rc=0
  err="$(GW_FAILOPEN="$(ngx_failopen)" GW_API="$API_DOMAIN" GW_CERT="$ccert" GW_KEY="$ckey" GW_MARK="$GW_MARK" \
    GW_META="$TMP/ngx.meta" awk "$NGX_AWK" "$TMP/ngx.orig" 2>&1 >"$TMP/ngx.new")" || rc=$?
  if [ "$rc" -ne 0 ]; then NGX_STATE=unrecognized; NGX_REASON="${err:-awk failed}"; return 1; fi
  NGX_SUB_DOMAIN="$(env_get "$TMP/ngx.meta" SUB_DOMAIN)"
  NGX_API="$(env_get "$TMP/ngx.meta" API)"
  case "$NGX_API" in
    nodomain) warn warn_ngx_api_nodomain ;;
    exists) warn warn_ngx_api_exists "$API_DOMAIN" ;;
    nocert) [ -n "$CERT_PATH" ] || warn warn_ngx_api_nocert "$API_DOMAIN" ;;
    nolisten) warn warn_ngx_api_nolisten ;;
  esac
  # Called from `||` contexts where errexit is off: every write is checked explicitly.
  { mkdir -p "$dest" && cp "$TMP/ngx.new" "$dest/remnawave-nginx.conf.gateway"; } || die err_ngx_write "$dest"
  diff -u --label "$NGX_FILE" --label "$NGX_FILE (gateway)" "$TMP/ngx.orig" "$TMP/ngx.new" >"$dest/remnawave-nginx.diff"
  [ $? -le 1 ] || die err_ngx_write "$dest"
  chmod 600 "$dest/remnawave-nginx.conf.gateway" "$dest/remnawave-nginx.diff" || die err_ngx_write "$dest"
  NGX_STATE=prepared
  return 0
}

show_diff() { # colored on a terminal
  local l
  while IFS= read -r l; do
    case "$l" in
      ---*|+++*) printf '%s%s%s\n' "$O_B" "$l" "$O_0" ;;
      @@*) printf '%s%s%s\n' "$O_C" "$l" "$O_0" ;;
      +*) printf '%s%s%s\n' "$O_G" "$l" "$O_0" ;;
      -*) printf '%s%s%s\n' "$O_R" "$l" "$O_0" ;;
      *) printf '%s\n' "$l" ;;
    esac
  done <"$1"
}

gw_ready() { curl -fsS --max-time 3 http://127.0.0.1:3021/readyz >/dev/null 2>&1; }

# ngx_apply: gateway ready -> backup -> in-place write -> nginx -t (restore on failure) -> reload.
ngx_apply() {
  local orig="$NGX_FILE" c="$NGX_CONTAINER" ts bak out i
  [ -n "$c" ] || { warn warn_ngx_no_container "$orig"; return 1; }
  if ! gw_ready; then
    warn warn_ngx_not_ready
    if ask q_ngx_start y; then
      info info_running "docker compose up -d"
      if ! (cd "$DIR" && docker compose up -d); then warn warn_ngx_up_failed; return 1; fi
      GW_STARTED=1
      info info_ngx_wait "$READY_WAIT"
      i=0
      while ! gw_ready && [ "$i" -lt "$READY_WAIT" ]; do sleep 1; i=$((i + 1)); done
    fi
    gw_ready || { warn warn_ngx_untouched; return 1; }
  fi
  ok ok_ngx_ready
  cmp -s "$orig" "$TMP/ngx.orig" || { warn warn_ngx_changed "$orig"; return 1; }

  ts="$(date -u +%Y%m%dT%H%M%SZ)"
  bak="$orig.pre-gateway-$ts"
  # Errexit is off here (called from `||`): every step that matters is checked explicitly.
  { cp -p "$orig" "$bak" && cmp -s "$orig" "$bak"; } || die err_ngx_backup "$bak"
  ok ok_ngx_backup "$(hb "$bak")"
  if [ -f "$NGX_RECORD" ] && [ "$(env_get "$NGX_RECORD" ORIGINAL)" = "$orig" ] && [ -f "$(env_get "$NGX_RECORD" BACKUP)" ]; then
    NGX_BACKUP="$(env_get "$NGX_RECORD" BACKUP)"
    info info_ngx_first "$NGX_BACKUP"
  else
    NGX_BACKUP="$bak"
    { printf 'ORIGINAL=%s\nBACKUP=%s\nCONTAINER=%s\nCREATED=%s\n' "$orig" "$bak" "$c" "$ts" >"$NGX_RECORD" &&
      chmod 600 "$NGX_RECORD"; } || die err_ngx_write "$NGX_RECORD"
  fi

  # Same inode: a bind-mounted single file keeps being seen by the container (never rename it).
  if ! cat "$NGX_PREP" >"$orig"; then
    cat "$bak" >"$orig"
    die err_ngx_write "$orig"
  fi
  ok ok_ngx_written "$(hb "$orig")"
  if ! out="$(docker exec "$c" nginx -t 2>&1)"; then
    cat "$bak" >"$orig"
    printf '%s\n' "$out" >&2
    die err_ngx_test "$orig" "$bak"
  fi
  ok ok_ngx_test
  if ! out="$(docker exec "$c" nginx -s reload 2>&1)"; then
    cat "$bak" >"$orig"
    printf '%s\n' "$out" >&2
    die err_ngx_reload "$orig" "$bak"
  fi
  ok ok_ngx_reloaded
  NGX_STATE=switched
  return 0
}

# ngx_flow DEST-DIR [dry]: detect, prepare into DEST-DIR, then ask (or --switch-nginx) and apply.
ngx_flow() {
  find_nginx
  case "$NGX_STATE" in
    none) warn warn_ngx_none; line "$(msg ngx_docs)"; return 0 ;;
    ambiguous) warn warn_ngx_ambiguous; line "$(msg ngx_docs)"; return 0 ;;
    network) warn warn_ngx_network "$NGX_CONTAINER" "$NGX_NETMODE"; line "$(msg ngx_docs)"; return 0 ;;
  esac
  if ! ngx_prepare "$1"; then
    case "$NGX_STATE" in
      applied) info info_ngx_applied "$NGX_FILE" ;;
      none) warn warn_ngx_none; line "$(msg ngx_docs)" ;;
      *) warn warn_ngx_unrec "$NGX_REASON"; line "$(msg ngx_docs)" ;;
    esac
    return 0
  fi
  if [ "${2:-}" = dry ]; then
    line "$(msg dry_ngx "$(hb "$NGX_FILE")")"
    show_diff "$1/remnawave-nginx.diff"
    return 0
  fi
  ok ok_ngx_prepared "$(hb "$NGX_PREP")" "$(hb "$NGX_DIFF")"
  if [ "$NO_SWITCH_NGINX" -eq 1 ]; then return 0; fi
  if [ "$INTERACTIVE" -eq 1 ]; then
    show_diff "$NGX_DIFF"
    ask q_ngx_switch n || { info info_ngx_not_switched; return 0; }
  elif [ "$SWITCH_NGINX" -eq 1 ]; then
    show_diff "$NGX_DIFF"
  else
    return 0
  fi
  ngx_apply || return 1
  return 0
}

sub_check_cmd() {
  local p="${SUB_PREFIX:-$(env_get "$DIR/.env" SUBSCRIPTION_PATH_PREFIX)}"
  printf "curl -sS -o /dev/null -w '%%{http_code}\\\\n' -H 'User-Agent: Happ/1.0' https://%s/%s<shortUuid>" \
    "${NGX_SUB_DOMAIN:-<subscription-domain>}" "${p:+$p/}"
}
dir_arg() { if [ "$DIR" != /opt/subscription-gateway ]; then printf ' --dir %s' "$DIR"; fi; }

# ------------------------------------------------------- rollback of the Nginx switch
if [ "$ROLLBACK_NGINX" -eq 1 ]; then
  step r_step
  [ -f "$NGX_RECORD" ] || die err_rb_none "$NGX_RECORD"
  rb_orig="$(env_get "$NGX_RECORD" ORIGINAL)"; rb_bak="$(env_get "$NGX_RECORD" BACKUP)"; rb_c="$(env_get "$NGX_RECORD" CONTAINER)"
  [ -f "$rb_bak" ] || die err_rb_missing "$rb_bak"
  [ -f "$rb_orig" ] || die err_rb_missing "$rb_orig"
  ok ok_rb_record "$(hb "$rb_orig")" "$(hb "$rb_bak")" "$(hb "$rb_c")"
  if cmp -s "$rb_orig" "$rb_bak"; then info info_rb_same "$rb_orig" "$rb_bak"; exit 0; fi
  TMP="$(mktemp -d)"
  diff -u --label "$rb_orig (now)" --label "$rb_bak" "$rb_orig" "$rb_bak" >"$TMP/rb.diff" || [ $? -eq 1 ]
  show_diff "$TMP/rb.diff"
  [ "$DRY_RUN" -eq 0 ] || { line "$(msg dry_head)"; exit 0; }
  if [ "$INTERACTIVE" -eq 1 ]; then
    ask q_rb n "$rb_orig" "$rb_bak" || { info info_ngx_not_switched; exit 0; }
  elif [ "$YES" -eq 0 ]; then
    die err_rb_yes
  fi
  cat "$rb_bak" >"$rb_orig"
  ok ok_rb_restored "$(hb "$rb_orig")" "$(hb "$rb_bak")"
  if ! out="$(docker exec "$rb_c" nginx -t 2>&1)"; then
    printf '%s\n' "$out" >&2
    die err_rb_test "$rb_c"
  fi
  ok ok_ngx_test
  if ! out="$(docker exec "$rb_c" nginx -s reload 2>&1)"; then printf '%s\n' "$out" >&2; die err_rb_reload "$rb_c"; fi
  mv "$NGX_RECORD" "$NGX_RECORD.rolled-back-$(date -u +%Y%m%dT%H%M%SZ)"
  ok ok_rb_done
  exit 0
fi

# ------------------------------------------- --switch-nginx on an existing installation
if [ "$SWITCH_ONLY" -eq 1 ]; then
  if [ "$DRY_RUN" -eq 1 ]; then step step_dry; else step n_step_1; fi
  ok ok_up_found "$(hb "$DIR")"
  API_DOMAIN="$(env_get "$DIR/.env" MANAGEMENT_TRUSTED_HOSTS)"; API_DOMAIN="${API_DOMAIN%%,*}"; API_DOMAIN="${API_DOMAIN// /}"
  API_DOMAIN="${API_DOMAIN,,}"
  if valid_domain "$API_DOMAIN"; then ok ok_up_domain "$(hb "$API_DOMAIN")"; discover_certs; else API_DOMAIN=""; fi
  if [ -n "$CERT_PATH" ]; then ok ok_cert_found "$(hb "$(cert_summary)")"; fi
  TMP="$(mktemp -d)"
  if [ "$DRY_RUN" -eq 1 ]; then
    line "$(msg dry_head)"
    ngx_flow "$TMP" dry
    exit 0
  fi
  step n_step_2
  rc=0; ngx_flow "$DIR/nginx" || rc=1
  step n_step_3
  case "$NGX_STATE" in
    switched)
      kv k_nginx "$(msg v_ngx_switched "$NGX_BACKUP")"
      line ""
      printf '%s%s%s\n' "$O_B" "$(msg ns_head)" "$O_0"
      line " $(msg ns_ngx_check)"; cmdl "$(sub_check_cmd)"
      line " $(msg ns_ngx_rollback)"; cmdl "sudo bash install.sh --rollback-nginx$(dir_arg)"
      if [ "$NGX_API" != added ]; then line " $(msg ns_api_manual)"; line "      $(msg ns_nginx_file "$(hb "$DIR/nginx/gateway-api.conf")")"; fi
      ;;
    prepared)
      kv k_nginx "$(msg v_ngx_prepared)"
      line ""
      printf '%s%s%s\n' "$O_B" "$(msg ns_head)" "$O_0"
      line " $(msg ns_ngx_switch "$(hb "$NGX_DIFF")")"; cmdl "sudo bash install.sh --switch-nginx$(dir_arg)"
      ;;
    applied) kv k_nginx "$(msg v_ngx_applied)" ;;
    *) kv k_nginx "$(msg v_ngx_manual)"; rc=1 ;;
  esac
  exit "$rc"
fi

# ------------------------------------------------------------------- upgrade
if [ "$UPGRADE" -eq 1 ]; then
  [ -f "$DIR/docker-compose.yml" ] && [ -f "$DIR/.env" ] || die err_up_noinstall "$DIR"
  for tool in curl sha256sum awk; do
    command -v "$tool" >/dev/null 2>&1 || die err_tool "$tool"
  done
  if [ "$DRY_RUN" -eq 1 ]; then step step_dry; else step u_step_1; fi
  CUR_IMAGE="$(env_get "$DIR/.env" GATEWAY_IMAGE)"
  ok ok_up_found "$(hb "$DIR")"
  ok ok_up_domain "$(hb "$(env_get "$DIR/.env" MANAGEMENT_TRUSTED_HOSTS)")"
  ok ok_up_image "$(hb "${CUR_IMAGE:-$(msg v_none)}")"

  if [ "$DRY_RUN" -eq 1 ]; then
    line "$(msg dry_head)"
    line "$(msg dry_up_plan "$(hb "$DIR")" "$CHANNEL" "${VERSION:+$(msg dry_version "$VERSION")}")"
    if [ "$CHANNEL" = dev ]; then line "$(msg u_dev_target "$IMAGE_BASE")"; fi
    exit 0
  fi

  step u_step_2
  TMP="$(mktemp -d)"
  if [ "$CHANNEL" = release ]; then
    get_release || die err_dl_release "$rel_base"
    verify_release
    ok ok_dl_release
    TARGET_IMAGE="$(env_get "$TMP/.env.example" GATEWAY_IMAGE)"
  else
    get_dev
    ok ok_dl_dev
    TARGET_IMAGE="${IMAGE_BASE}:dev"
  fi
  ok ok_up_target "$(hb "$TARGET_IMAGE")"

  if [ "$CUR_IMAGE" = "$TARGET_IMAGE" ] && [ "$FORCE" -eq 0 ]; then
    info info_up_same "$TARGET_IMAGE"
    exit 0
  fi

  step u_step_3
  umask 077
  TS="$(date -u +%Y%m%dT%H%M%SZ)"
  BACKUPS=()
  backup() { # relative path inside $DIR; same mode, secrets stay 600
    cp -p "$DIR/$1" "$DIR/$1.bak-$TS"
    [ "$1" != .env ] || chmod 600 "$DIR/$1.bak-$TS"
    BACKUPS+=("$DIR/$1.bak-$TS")
    ok ok_up_backup "$(hb "$DIR/$1.bak-$TS")"
  }
  backup docker-compose.yml
  backup .env
  if [ -f "$DIR/nginx/gateway-api.conf" ]; then backup nginx/gateway-api.conf; fi

  install -m 644 "$TMP/docker-compose.yml" "$DIR/docker-compose.yml"
  ok ok_up_compose
  set_env "$DIR/.env" GATEWAY_IMAGE "$TARGET_IMAGE"
  ok ok_up_env

  # Keys that exist in the new .env.example but not in .env: appended with the example defaults.
  ADDED=()
  while IFS= read -r l; do
    key="${l%%=*}"
    grep -q "^$key=" "$DIR/.env" && continue
    if [[ "$l" == *REPLACE_* ]]; then warn warn_up_missing_secret "$key"; continue; fi
    if [ "${#ADDED[@]}" -eq 0 ]; then printf '\n# added by install.sh --upgrade %s\n' "$TS" >>"$DIR/.env"; fi
    printf '%s\n' "$l" >>"$DIR/.env"
    ADDED+=("$key")
  done < <(grep -E '^[A-Z][A-Z0-9_]*=' "$TMP/.env.example" || true)
  chmod 600 "$DIR/.env"
  if [ "${#ADDED[@]}" -gt 0 ]; then ok ok_up_added "$(hb "${ADDED[*]}")"; fi

  (cd "$DIR" && docker compose config -q >/dev/null 2>&1) || {
    if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
      die err_up_config "$DIR" "$DIR/docker-compose.yml.bak-$TS" "$DIR/.env.bak-$TS"
    fi
  }

  step u_step_4
  line "$(msg sum_up_head "$(hb "$DIR")")"
  kv k_domain_env "$(env_get "$DIR/.env" MANAGEMENT_TRUSTED_HOSTS)"
  printf '%s%s%s\n' "$(msg k_image)" "$(hb "${CUR_IMAGE:-$(msg v_none)}")" " -> $(hb "$TARGET_IMAGE")"
  kv k_backups "${BACKUPS[*]##*/}"
  if [ "${#ADDED[@]}" -gt 0 ]; then kv k_added "${ADDED[*]}"; else kv k_added "$(msg u_none)"; fi
  line ""
  printf '%s%s%s\n' "$O_B" "$(msg ns_head)" "$O_0"
  un=1
  unum() { printf ' %s%d.%s %s\n' "$O_B" "$un" "$O_0" "$1"; un=$((un + 1)); }
  unum "$(msg u_ns_pull)"
  cmdl "cd $DIR && docker compose pull && docker compose up -d"
  unum "$(msg u_ns_check)"
  cmdl "curl -fsS http://127.0.0.1:3021/readyz"
  unum "$(msg u_ns_rollback)"
  cmdl "cd $DIR && cp -p .env.bak-$TS .env && cp -p docker-compose.yml.bak-$TS docker-compose.yml"
  cmdl "docker compose up -d"
  line ""
  line "$(msg u_ns_docs)"
  exit 0
fi

# ------------------------------------------------------------------ preflight
if [ "$DRY_RUN" -eq 1 ]; then step step_dry; else step step_1; fi
for tool in docker curl openssl sha256sum awk; do
  command -v "$tool" >/dev/null 2>&1 || die err_tool "$tool"
done
docker compose version >/dev/null 2>&1 || die err_compose
docker info >/dev/null 2>&1 || die err_docker

if [ -e "$DIR" ] && [ "$FORCE" -eq 0 ]; then
  if [ ! -d "$DIR" ] || [ -n "$(ls -A "$DIR" 2>/dev/null)" ]; then
    die err_exists "$DIR"
  fi
fi
ok ok_env

# --------------------------------------------------------------------- input
if [ -z "$API_DOMAIN" ]; then
  if [ "$INTERACTIVE" -eq 1 ]; then
    prompt p_domain
    read -r API_DOMAIN || true
  else
    die err_domain_required
  fi
fi
API_DOMAIN="${API_DOMAIN,,}"
valid_domain "$API_DOMAIN" || die err_domain_invalid "$API_DOMAIN"
ok ok_domain "$(hb "$API_DOMAIN")"


# ----------------------------------------------------------------- detection

NETWORK="remnawave-network"
NETWORK_FOUND=0
if docker network ls --format '{{.Name}}' 2>/dev/null | grep -qx 'remnawave-network'; then
  NETWORK_FOUND=1
else
  warn warn_no_network
fi

SUB_URL=""
if [ "$NETWORK_FOUND" -eq 1 ]; then
  mapfile -t sub_names < <(docker ps --filter "network=$NETWORK" --format '{{.Names}}' 2>/dev/null | grep 'subscription-page' || true)
  if [ "${#sub_names[@]}" -gt 0 ]; then
    if [ "${#sub_names[@]}" -gt 1 ]; then choose choose_sub -- "${sub_names[@]}"; else CHOICE=1; fi
    cname="${sub_names[$((CHOICE - 1))]}"
    real="$(docker inspect --format '{{.Name}}' "$cname" 2>/dev/null || true)"; real="${real#/}"
    if [ -n "$real" ]; then cname="$real"; fi
    port="$(docker inspect --format '{{range $p, $_ := .Config.ExposedPorts}}{{println $p}}{{end}}' "$cname" 2>/dev/null | sed -n 's|^\([0-9][0-9]*\)/.*|\1|p' | head -n1 || true)"
    [ -n "$port" ] || port=3010
    if [[ "$cname" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]]; then SUB_URL="http://${cname}:${port}"; fi
  fi
fi

SUB_PREFIX=""
if [ -n "$REMNAWAVE_DIR" ] && [ -r "$REMNAWAVE_DIR/.env" ]; then
  raw="$(grep -m1 '^CUSTOM_SUB_PREFIX=' "$REMNAWAVE_DIR/.env" 2>/dev/null || true)"
  raw="${raw#CUSTOM_SUB_PREFIX=}"; raw="${raw%\"}"; raw="${raw#\"}"; raw="${raw%\'}"; raw="${raw#\'}"
  raw="${raw#/}"; raw="${raw%/}"
  if [[ "$raw" =~ ^[A-Za-z0-9_-]+$ ]]; then SUB_PREFIX="$raw"; fi
fi

# ----------------------------------------------------------------- dry run
if [ "$DRY_RUN" -eq 1 ]; then
  discover_certs
  line "$(msg dry_head)"
  line "$(msg dry_install "$(hb "$DIR")" "$CHANNEL" "${VERSION:+$(msg dry_version "$VERSION")}")"
  line "$(msg dry_write)"
  line "$(msg dry_domain "$(hb "$API_DOMAIN")")"
  line "$(msg dry_net "$(hb "$NETWORK")" "$NETWORK_FOUND")"
  line "$(msg dry_sub "$(hb "${SUB_URL:-$(msg v_sub_none)}")")"
  line "$(msg dry_prefix "$(hb "${SUB_PREFIX:-$(msg v_none)}")")"
  line "$(msg dry_cert "$(hb "$(cert_summary)")")"
  if [ -z "$CERT_PATH" ] && [ "$NO_ISSUE" -eq 0 ]; then line "$(msg dry_offer "$API_DOMAIN")"; fi
  TMP="$(mktemp -d)"
  ngx_flow "$TMP" dry
  exit 0
fi

# ---------------------------------------------------------------- download
step step_2
TMP="$(mktemp -d)"

if [ "$CHANNEL" = release ]; then
  if ! get_release; then
    if [ -n "$EXPLICIT_CHANNEL" ]; then
      die err_dl_release "$rel_base"
    fi
    warn warn_no_release
    CHANNEL=dev
  else
    verify_release
    ok ok_dl_release
  fi
fi
if [ "$CHANNEL" = dev ]; then
  get_dev
  ok ok_dl_dev
fi

# ------------------------------------------------------------------- install
step step_3
umask 077
mkdir -p "$DIR/nginx"
chmod 700 "$DIR"
install -m 644 "$TMP/docker-compose.yml" "$DIR/docker-compose.yml"

ENV_STATE="$(msg env_created)"
if [ -e "$DIR/.env" ]; then
  ENV_STATE="$(msg env_kept)"
  grep -q "^MANAGEMENT_TRUSTED_HOSTS=.*${API_DOMAIN//./\\.}" "$DIR/.env" ||
    warn warn_trusted "$API_DOMAIN"
else
  cp "$TMP/.env.example" "$DIR/.env"
  chmod 600 "$DIR/.env"
  if [ "$CHANNEL" = dev ]; then set_env "$DIR/.env" GATEWAY_IMAGE "${IMAGE_BASE}:dev"; fi
  set_env "$DIR/.env" POSTGRES_PASSWORD "$(openssl rand -hex 32)"
  set_env "$DIR/.env" MANAGEMENT_TRUSTED_HOSTS "$API_DOMAIN"
  if [ "$FAIL_CLOSED" -eq 1 ]; then set_env "$DIR/.env" FAIL_OPEN_ENABLED false; else set_env "$DIR/.env" FAIL_OPEN_ENABLED true; fi
  if [ "$NETWORK_FOUND" -eq 1 ]; then set_env "$DIR/.env" REMNAWAVE_NETWORK "$NETWORK"; fi
  if [ -n "$SUB_URL" ]; then set_env "$DIR/.env" REMNAWAVE_SUBSCRIPTION_URL "$SUB_URL"; fi
  if [ -n "$SUB_PREFIX" ]; then set_env "$DIR/.env" SUBSCRIPTION_PATH_PREFIX "$SUB_PREFIX"; fi
fi
chmod 600 "$DIR/.env"
ok ok_config "$(hb "$DIR")"

# ------------------------------------------------- optional certificate issuance

local_addrs() { ip -o addr 2>/dev/null | awk '{ sub(/\/.*/, "", $4); print $4 }'; }

issue_cert() {
  local want=0 addrs here a certbot_args email_args=() live dist
  if [ "$ISSUE_CERT" -eq 1 ]; then
    want=1
  elif [ "$INTERACTIVE" -eq 1 ]; then
    ask q_issue y "$API_DOMAIN" && want=1
  fi
  [ "$want" -eq 1 ] || return 0

  if ! command -v certbot >/dev/null 2>&1; then
    # shellcheck source=/dev/null
    dist="$(. /etc/os-release 2>/dev/null && printf '%s' "${ID:-}${ID_LIKE:+ $ID_LIKE}")"
    case " $dist " in
      *" debian "*|*" ubuntu "*) warn warn_certbot_apt ;;
      *" fedora "*|*" rhel "*|*" centos "*) warn warn_certbot_dnf ;;
      *) warn warn_certbot_other ;;
    esac
    return 0
  fi

  # DNS must point here (local check only, no external lookup services).
  addrs="$(getent ahosts "$API_DOMAIN" 2>/dev/null | awk '{ print $1 }' | sort -u || true)"
  here=0
  if [ -n "$addrs" ]; then
    for a in $addrs; do
      if local_addrs | grep -qxF "$a"; then here=1; break; fi
    done
  fi
  if [ "$here" -eq 0 ]; then
    if [ -z "$addrs" ]; then warn warn_dns_unresolved "$API_DOMAIN"; else warn warn_dns_mismatch "$API_DOMAIN" "${addrs//$'\n'/ }"; fi
    ask q_dns_continue n || { warn warn_issue_skipped; return 0; }
  fi

  if [ -n "$WEBROOT" ]; then
    [ -d "$WEBROOT" ] || { warn warn_webroot_dir "$WEBROOT"; return 0; }
    certbot_args=(--webroot -w "$WEBROOT")
  elif ss -ltn 2>/dev/null | awk '$4 ~ /:80$/ { f = 1 } END { exit !f }'; then
    warn warn_port80
    warn warn_port80_a
    warn warn_port80_b
    return 0
  else
    certbot_args=(--standalone)
  fi

  email="$EMAIL"
  if [ -z "$email" ] && [ "$INTERACTIVE" -eq 1 ]; then
    prompt p_email
    read -r email || email=""
    if [ -n "$email" ] && ! [[ "$email" =~ ^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$ ]]; then warn warn_email_invalid; return 0; fi
  fi
  if [ -n "$email" ]; then
    email_args=(-m "$email")
  else
    if [ "$INTERACTIVE" -eq 1 ] && ask q_no_email n; then
      email_args=(--register-unsafely-without-email)
    else
      warn warn_need_email
      return 0
    fi
  fi

  certbot_args+=(certonly -d "$API_DOMAIN" --non-interactive --agree-tos "${email_args[@]}")
  if [ "$STAGING" -eq 1 ]; then certbot_args+=(--staging); warn warn_staging; fi
  info info_running "certbot ${certbot_args[*]}"
  if ! certbot "${certbot_args[@]}"; then
    warn warn_certbot_failed
    return 0
  fi
  live="${GATEWAY_INSTALL_LETSENCRYPT_LIVE:-/etc/letsencrypt/live}/$API_DOMAIN"
  if [ -r "$live/fullchain.pem" ] || [ -e "$live/fullchain.pem" ]; then
    CERT_NAME="$API_DOMAIN"; CERT_SANS="$API_DOMAIN"; CERT_PATH="$live/fullchain.pem"; KEY_PATH="$live/privkey.pem"
    CERT_EXPIRY="$(openssl x509 -in "$CERT_PATH" -noout -enddate 2>/dev/null | sed -n 's/^notAfter=//p' | { read -r d; date -u -d "$d" +%Y-%m-%d 2>/dev/null; } || true)"
    [ -n "$CERT_EXPIRY" ] || CERT_EXPIRY="$(msg v_see_certbot)"
    CERT_ISSUED=1
  else
    warn warn_no_fullchain "$live/fullchain.pem"
  fi
  return 0
}

step step_4
discover_certs
if [ -n "$CERT_PATH" ]; then
  ok ok_cert_found "$(hb "$(cert_summary)")"
else
  info info_cert_none "$API_DOMAIN"
  if [ "$NO_ISSUE" -eq 0 ]; then issue_cert; fi
  if [ -n "$CERT_PATH" ]; then ok ok_cert_found "$(hb "$(cert_summary)")"; fi
fi

CERT_LINE="${CERT_PATH:-/etc/letsencrypt/live/CHANGE_ME/fullchain.pem}"
KEY_LINE="${KEY_PATH:-/etc/letsencrypt/live/CHANGE_ME/privkey.pem}"
if [ -n "$CERT_PATH" ]; then
  CERT_NOTE="# Certificate found on this server: $CERT_NAME ($CERT_SANS), expires $CERT_EXPIRY."
else
  CERT_NOTE="# No certificate covering $API_DOMAIN was found: replace CHANGE_ME with your certificate name."
fi

read -r -d '' TEMPLATE <<'NGINX' || true
# Management API of the Remnawave Subscription Gateway, generated by install.sh.
@@CERT_NOTE@@
# Needs host-network Nginx (the gateway listens on 127.0.0.1:3021). If your config already
# defines the upstream "gateway_management" or the limit_req_zone "gateway_api" (for example from
# the fail-open/fail-closed examples), remove the duplicates below.
upstream gateway_management { server 127.0.0.1:3021; keepalive 16; }
limit_req_zone $binary_remote_addr zone=gateway_api:10m rate=20r/s;
log_format gateway_api_safe '$remote_addr $request_method $status $request_time';

server {
    listen 443 ssl;
    http2 on;
    server_name @@DOMAIN@@;
    ssl_certificate @@CERT@@;
    ssl_certificate_key @@KEY@@;
    client_max_body_size 256k;
    access_log /var/log/nginx/gateway-api.access.log gateway_api_safe;
    location /api/v1/ {
        # Optional: allow 203.0.113.10; deny all;
        limit_req zone=gateway_api burst=40 nodelay;
        limit_req_status 429;
        proxy_pass http://gateway_management;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header Connection "";
        proxy_set_header Authorization $http_authorization;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_connect_timeout 2s;
        proxy_read_timeout 10s;
        proxy_intercept_errors off;
        proxy_next_upstream off;
    }
    location / { return 404; }
}
NGINX
TEMPLATE="${TEMPLATE//@@CERT_NOTE@@/$CERT_NOTE}"
TEMPLATE="${TEMPLATE//@@DOMAIN@@/$API_DOMAIN}"
TEMPLATE="${TEMPLATE//@@CERT@@/$CERT_LINE}"
TEMPLATE="${TEMPLATE//@@KEY@@/$KEY_LINE}"
printf '%s\n' "$TEMPLATE" >"$DIR/nginx/gateway-api.conf"
chmod 644 "$DIR/nginx/gateway-api.conf"
ok ok_nginx "$(hb "$DIR/nginx/gateway-api.conf")"

(cd "$DIR" && docker compose config -q) || die err_compose_config "$DIR"

# ------------------------------------------------------- Remnawave Nginx (optional)
step step_5
ngx_flow "$DIR/nginx" || true

# ------------------------------------------------------------------- summary
step step_6
if [ "$NGX_STATE" = switched ]; then line "$(msg sum_head_up "$(hb "$DIR")")"
elif [ "$GW_STARTED" -eq 1 ]; then line "$(msg sum_head_started "$(hb "$DIR")")"
else line "$(msg sum_head "$(hb "$DIR")")"; fi
kv k_channel "$CHANNEL"
kv k_env "$ENV_STATE"
kv k_domain "$API_DOMAIN"
if [ "$NETWORK_FOUND" -eq 1 ]; then kv k_network "$NETWORK"; else kv k_network "$NETWORK ($(msg v_net_none))"; fi
printf '%s%s%s\n' "$(msg k_sub)" "$(hb "${SUB_URL:-$(msg v_sub_none)}")" "${SUB_PREFIX:+$(msg v_prefix "$(hb "$SUB_PREFIX")")}"
kv k_cert "$(cert_summary)"
case "$NGX_STATE" in
  switched) kv k_nginx "$(msg v_ngx_switched "$NGX_BACKUP")" ;;
  prepared) kv k_nginx "$(msg v_ngx_prepared)" ;;
  applied) kv k_nginx "$(msg v_ngx_applied)" ;;
  *) kv k_nginx "$(msg v_ngx_manual)" ;;
esac
line ""
printf '%s%s%s\n' "$O_B" "$(msg ns_head)" "$O_0"
n=1
num() { printf ' %s%d.%s %s\n' "$O_B" "$n" "$O_0" "$1"; n=$((n + 1)); }
if [ -z "$CERT_PATH" ]; then
  num "$(msg ns_cert "$(hb "$API_DOMAIN")" "$(hb "$DIR/nginx/gateway-api.conf")")"
  cmdl "sudo certbot certonly --standalone -d $API_DOMAIN"
  line "    $(msg ns_wild) ${O_M}sudo certbot certonly --manual --preferred-challenges dns -d '*.${API_DOMAIN#*.}'${O_0})"
fi
case "$NGX_STATE" in
  switched)
    num "$(msg ns_ngx_check)"
    cmdl "$(sub_check_cmd)"
    num "$(msg ns_ngx_rollback)"
    cmdl "sudo bash install.sh --rollback-nginx$(dir_arg)"
    ;;
  prepared)
    num "$(msg ns_start)"
    cmdl "cd $DIR && docker compose up -d && curl -fsS http://127.0.0.1:3021/readyz"
    num "$(msg ns_ngx_switch "$(hb "$NGX_DIFF")")"
    cmdl "sudo bash install.sh --switch-nginx$(dir_arg)"
    ;;
  applied)
    num "$(msg ns_start)"
    cmdl "cd $DIR && docker compose up -d && curl -fsS http://127.0.0.1:3021/readyz"
    ;;
  *)
    num "$(msg ns_nginx)"
    line "      $(msg ns_nginx_file "$(hb "$DIR/nginx/gateway-api.conf")")"
    num "$(msg ns_start)"
    cmdl "cd $DIR && docker compose up -d && curl -fsS http://127.0.0.1:3021/readyz"
    ;;
esac
if { [ "$NGX_STATE" = switched ] || [ "$NGX_STATE" = prepared ]; } && [ "$NGX_API" != added ]; then
  num "$(msg ns_api_manual)"
  line "      $(msg ns_nginx_file "$(hb "$DIR/nginx/gateway-api.conf")")"
fi
line ""
line "$(msg ns_token)"
cmdl "cd $DIR && docker compose exec gateway gateway token:create"
