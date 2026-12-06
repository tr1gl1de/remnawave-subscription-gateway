#!/usr/bin/env bash
# Remnawave Subscription Gateway installer: prepares a Docker Compose stack, does NOT start it.
#
#   curl -fsSLO https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/install.sh
#   less install.sh        # read it before you run it
#   sudo bash install.sh
#
# The only required input is the management API domain (asked if missing). Everything else is
# autodetected. Certificates and the Remnawave Nginx config are only read, never changed.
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

TMP=""
cleanup() { if [ -n "$TMP" ]; then rm -rf "$TMP"; fi; return 0; }
trap cleanup EXIT

# ----------------------------------------------------------- language and colors
# Every user-facing string lives in the two catalogs below; msg KEY [args...] prints it with printf.
declare -A M_en M_ru

M_en[w_prefix]="WARNING: ";                      M_ru[w_prefix]="ВНИМАНИЕ: "
M_en[e_prefix]="ERROR: ";                        M_ru[e_prefix]="ОШИБКА: "
M_en[step_1]="1/5 Checking the environment";     M_ru[step_1]="1/5 Проверка окружения"
M_en[step_2]="2/5 Downloading files";            M_ru[step_2]="2/5 Загрузка файлов"
M_en[step_3]="3/5 Configuring";                  M_ru[step_3]="3/5 Настройка"
M_en[step_4]="4/5 Certificate";                  M_ru[step_4]="4/5 Сертификат"
M_en[step_5]="5/5 Done";                         M_ru[step_5]="5/5 Готово"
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
M_en[warn_port80]="TCP port 80 is busy (probably your Nginx). The script never stops or reconfigures Nginx. Options:"
M_ru[warn_port80]="TCP-порт 80 занят (вероятно, вашим Nginx). Скрипт никогда не останавливает и не меняет Nginx. Варианты:"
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
M_en[ns_nginx]="Configure Nginx yourself (this script never touches it). Reference server block with the certificate paths:"
M_ru[ns_nginx]="Настройте Nginx сами (скрипт его не трогает). Эталонный серверный блок с путями сертификата:"
M_en[ns_nginx_file]="%s   (steps: docs/install/docker-compose.md, section \"Switch the Remnawave Nginx\")"
M_ru[ns_nginx_file]="%s   (шаги: docs/install/docker-compose.md, раздел «Переключите Nginx Remnawave на шлюз»)"
M_en[ns_start]="Start the gateway and check it:"
M_ru[ns_start]="Запустите шлюз и проверьте его:"
M_en[ns_token]="Then create an API token:";      M_ru[ns_token]="Затем создайте токен API:"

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
O_B=""; O_C=""; O_G=""; O_M=""; O_0=""; E_B=""; E_Y=""; E_R=""; E_0=""
if [ "$NO_COLOR_FLAG" -eq 0 ] && [ -z "${NO_COLOR:-}" ] && [ -n "${TERM:-}" ] && [ "${TERM:-}" != dumb ]; then
  if [ -t 1 ]; then O_B=$'\033[1m'; O_C=$'\033[36m'; O_G=$'\033[32m'; O_M=$'\033[1;35m'; O_0=$'\033[0m'; fi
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

Устанавливает шлюз как Docker Compose-стек. Не запускает его.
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
  --help                этот текст
USAGE
  else
    cat <<'USAGE'
Usage: sudo bash install.sh [options]
       sudo bash install.sh --upgrade [--version X.Y.Z] [--channel release|dev] [--dir PATH]

Installs the gateway as a Docker Compose stack. Does not start it.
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

# ----------------------------------------------------------------- detection
if [ -z "$REMNAWAVE_DIR" ] && [ -f /opt/remnawave/.env ]; then REMNAWAVE_DIR=/opt/remnawave; fi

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

# ------------------------------------------------------------------- summary
step step_5
line "$(msg sum_head "$(hb "$DIR")")"
kv k_channel "$CHANNEL"
kv k_env "$ENV_STATE"
kv k_domain "$API_DOMAIN"
if [ "$NETWORK_FOUND" -eq 1 ]; then kv k_network "$NETWORK"; else kv k_network "$NETWORK ($(msg v_net_none))"; fi
printf '%s%s%s\n' "$(msg k_sub)" "$(hb "${SUB_URL:-$(msg v_sub_none)}")" "${SUB_PREFIX:+$(msg v_prefix "$(hb "$SUB_PREFIX")")}"
kv k_cert "$(cert_summary)"
line ""
printf '%s%s%s\n' "$O_B" "$(msg ns_head)" "$O_0"
n=1
num() { printf ' %s%d.%s %s\n' "$O_B" "$n" "$O_0" "$1"; n=$((n + 1)); }
if [ -z "$CERT_PATH" ]; then
  num "$(msg ns_cert "$(hb "$API_DOMAIN")" "$(hb "$DIR/nginx/gateway-api.conf")")"
  cmdl "sudo certbot certonly --standalone -d $API_DOMAIN"
  line "    $(msg ns_wild) ${O_M}sudo certbot certonly --manual --preferred-challenges dns -d '*.${API_DOMAIN#*.}'${O_0})"
fi
num "$(msg ns_nginx)"
line "      $(msg ns_nginx_file "$(hb "$DIR/nginx/gateway-api.conf")")"
num "$(msg ns_start)"
cmdl "cd $DIR && docker compose up -d && curl -fsS http://127.0.0.1:3021/readyz"
line ""
line "$(msg ns_token)"
cmdl "cd $DIR && docker compose exec gateway gateway token:create"
