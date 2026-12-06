#!/usr/bin/env bash
# Offline tests for deploy/install.sh: docker, certbot and curl are stubbed through PATH.
# Needs bash, openssl, GNU coreutils. Run: bash tests/install/test_install.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
INSTALL="$ROOT/deploy/install.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

STUBS="$T/stubs"; CERTBOT_DIR="$T/certbot-bin"; FIX="$T/fixtures"; LIVE="$T/live"
mkdir -p "$STUBS" "$CERTBOT_DIR" "$FIX" "$LIVE" "$T/remnawave"
export STUB_LOG="$T/calls.log" FIXTURES="$FIX" LE_LIVE="$T/le-live" GATEWAY_INSTALL_LETSENCRYPT_LIVE="$T/le-live"
: >"$STUB_LOG"

fails=0
pass() { printf 'ok   %s\n' "$1"; }
fail() { printf 'FAIL %s\n' "$1"; fails=$((fails + 1)); }
check() { # description command...
  local d="$1"; shift
  if "$@" >/dev/null 2>&1; then pass "$d"; else fail "$d"; fi
}

# ---- fixture certificates
mkcert() { # dir cn sans [days]
  mkdir -p "$LIVE/$1"
  openssl req -x509 -newkey rsa:2048 -nodes -days "${4:-30}" -subj "/CN=$2" -addext "subjectAltName=$3" \
    -keyout "$LIVE/$1/privkey.pem" -out "$LIVE/$1/fullchain.pem" 2>/dev/null
}
mkcert example.com example.com "DNS:example.com,DNS:*.example.com"
mkcert other.org other.org "DNS:other.org,DNS:www.other.org"
# Expired certificate: signed with `openssl ca` and a past validity window.
mkdir -p "$T/ca" "$LIVE/expired"
: >"$T/ca/index.txt"; echo 01 >"$T/ca/serial"
cat >"$T/ca/ca.cnf" <<CNF
[ca]
default_ca = c
[c]
database = $T/ca/index.txt
new_certs_dir = $T/ca
serial = $T/ca/serial
default_md = sha256
policy = p
copy_extensions = copy
unique_subject = no
[p]
commonName = supplied
CNF
openssl req -newkey rsa:2048 -nodes -subj "/CN=gateway-api.example.com" -addext "subjectAltName=DNS:gateway-api.example.com" \
  -keyout "$LIVE/expired/privkey.pem" -out "$T/ca/req.pem" 2>/dev/null
openssl ca -batch -selfsign -config "$T/ca/ca.cnf" -keyfile "$LIVE/expired/privkey.pem" -in "$T/ca/req.pem" \
  -out "$LIVE/expired/fullchain.pem" -startdate 20200101000000Z -enddate 20200102000000Z -notext 2>/dev/null

# ---- stubs
cat >"$STUBS/docker" <<'SH'
#!/usr/bin/env bash
echo "docker $*" >>"$STUB_LOG"
case "$1 $2" in
  "info "*) exit 0 ;;
  "compose version") echo "Docker Compose version v2.29.0"; exit 0 ;;
  "network ls") printf 'bridge\nremnawave-network\n'; exit 0 ;;
  "ps --filter") printf 'remnawave-subscription-page\nremnawave-nginx\n'; exit 0 ;;
  "ps --format") [ -z "${NGINX_CONF:-}" ] || printf 'remnawave\nremnawave-nginx\nremnawave-subscription-page\n'; exit 0 ;;
  "inspect --format")
    case "$3" in
      *Mounts*)
        if [ "$4" = remnawave-nginx ] && [ -n "${NGINX_CONF:-}" ]; then
          printf '%s\t%s\n' "$NGINX_CONF" /etc/nginx/conf.d/default.conf
          [ -z "${NGINX_SSL:-}" ] || printf '%s\t%s\n' "$NGINX_SSL" "${NGINX_SSL_DST:-/etc/nginx/ssl}"
          printf '/var/log/stub\t/var/log/nginx\n'
        fi ;;
      *NetworkMode*) echo "${NGINX_NETMODE:-host}" ;;
      *ExposedPorts*) echo "3010/tcp" ;;
      *) echo "/remnawave-subscription-page" ;;
    esac
    exit 0 ;;
  "exec "*)
    shift 2
    if [ "$*" = "nginx -t" ]; then
      [ -z "${NGINX_T_SNAPSHOT:-}" ] || cp "$NGINX_CONF" "$NGINX_T_SNAPSHOT"
      if [ -n "${NGINX_T_FAIL:-}" ]; then echo "nginx: [emerg] stub test failure" >&2; exit 1; fi
      echo "nginx: configuration file test is successful" >&2
    fi
    exit 0 ;;
esac
if [ "$1" = compose ]; then
  if [ "${2:-}" = up ] && [ -n "${UP_MAKES_READY:-}" ]; then touch "$READY_FILE"; fi
  exit 0
fi
exit 0
SH
cat >"$STUBS/curl" <<'SH'
#!/usr/bin/env bash
echo "curl $*" >>"$STUB_LOG"
case "$*" in *127.0.0.1:3021/readyz*) [ -n "${READY_FILE:-}" ] && [ -e "$READY_FILE" ] && exit 0; exit 7 ;; esac
out=""; url=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift 2 ;; http*) url="$1"; shift ;; *) shift ;; esac
done
src="$FIXTURES/$(basename "$url")"
[ -n "${CURL_FAIL:-}" ] && exit 22
case "$url" in *releases/*) [ -n "${NO_RELEASE:-}" ] && exit 22; src="$FIXTURES/release/$(basename "$url")" ;; esac
[ -f "$src" ] || exit 22
cp "$src" "$out"
SH
cat >"$CERTBOT_DIR/certbot" <<SH
#!/usr/bin/env bash
echo "certbot \$*" >>"\$STUB_LOG"
if [ "\$1" = certonly ] || [[ " \$* " == *" certonly "* ]]; then
  d=""; while [ \$# -gt 0 ]; do [ "\$1" = -d ] && d="\$2"; shift; done
  mkdir -p "\$LE_LIVE/\$d"
  cp "$LIVE/example.com/fullchain.pem" "\$LE_LIVE/\$d/fullchain.pem"
  cp "$LIVE/example.com/privkey.pem" "\$LE_LIVE/\$d/privkey.pem"
  exit 0
fi
if [ -n "\${CERTBOT_EMPTY:-}" ]; then echo "No certificates found."; exit 0; fi
cat <<OUT
Found the following certs:
  Certificate Name: example.com
    Serial Number: 1
    Key Type: ECDSA
    Domains: example.com *.example.com
    Expiry Date: 2099-01-01 00:00:00+00:00 (VALID: 30 days)
    Certificate Path: $LIVE/example.com/fullchain.pem
    Private Key Path: $LIVE/example.com/privkey.pem
  Certificate Name: old
    Domains: gateway-api.example.com
    Expiry Date: 2020-01-02 00:00:00+00:00 (INVALID: EXPIRED)
    Certificate Path: $LIVE/expired/fullchain.pem
    Private Key Path: $LIVE/expired/privkey.pem
OUT
SH
cat >"$STUBS/getent" <<'SH'
#!/usr/bin/env bash
echo "${GETENT_ADDR:-203.0.113.5} STREAM $2"
SH
cat >"$STUBS/ip" <<'SH'
#!/usr/bin/env bash
echo "2: eth0    inet 203.0.113.5/24 brd 203.0.113.255 scope global eth0"
SH
cat >"$STUBS/ss" <<'SH'
#!/usr/bin/env bash
echo "State Recv-Q Send-Q Local Address:Port Peer Address:Port"
[ -z "${SS_BUSY:-}" ] || echo "LISTEN 0 511 0.0.0.0:80 0.0.0.0:*"
echo "LISTEN 0 128 0.0.0.0:22 0.0.0.0:*"
SH
chmod +x "$STUBS"/* "$CERTBOT_DIR/certbot"

# ---- release / dev fixtures
mkdir -p "$FIX/release"
cp "$ROOT/deploy/docker-compose.yml" "$FIX/docker-compose.yml"
cp "$ROOT/deploy/.env.example" "$FIX/.env.example"
cp "$ROOT/deploy/docker-compose.yml" "$FIX/release/docker-compose.yml"
sed 's|^GATEWAY_IMAGE=.*|GATEWAY_IMAGE=ghcr.io/tr1gl1de/remnawave-subscription-gateway:9.9.9|' "$ROOT/deploy/.env.example" >"$FIX/release/.env.example"
(cd "$FIX/release" && sha256sum docker-compose.yml .env.example >SHA256SUMS)

printf 'CUSTOM_SUB_PREFIX=sub\nOTHER=1\n' >"$T/remnawave/.env"

run() { # args...: run installer with stubs on PATH
  PATH="$STUBS:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$LIVE/*/fullchain.pem" \
    bash "$INSTALL" --lang en --remnawave-dir "$T/remnawave" "$@"
}
run_certbot() {
  PATH="$STUBS:$CERTBOT_DIR:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$LIVE/*/fullchain.pem" \
    bash "$INSTALL" --lang en --remnawave-dir "$T/remnawave" "$@"
}
val() { grep -m1 "^$2=" "$1/.env" | cut -d= -f2-; }
DOMAIN=gateway-api.example.com

# ---- 1. dev channel, certbot present, wildcard found
D="$T/inst1"
run_certbot --channel dev --dir "$D" --api-domain "$DOMAIN" --yes >"$T/out1" 2>&1 </dev/null || { cat "$T/out1"; fail "install runs"; }
check "image is :dev" test "$(val "$D" GATEWAY_IMAGE)" = "ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev"
check "trusted host set" test "$(val "$D" MANAGEMENT_TRUSTED_HOSTS)" = "$DOMAIN"
check "fail-open default" test "$(val "$D" FAIL_OPEN_ENABLED)" = true
check "network detected" test "$(val "$D" REMNAWAVE_NETWORK)" = remnawave-network
check "subscription url detected" test "$(val "$D" REMNAWAVE_SUBSCRIPTION_URL)" = "http://remnawave-subscription-page:3010"
check "prefix from Remnawave .env" test "$(val "$D" SUBSCRIPTION_PATH_PREFIX)" = sub
check "postgres password is 64 hex" bash -c "[[ \"$(val "$D" POSTGRES_PASSWORD)\" =~ ^[0-9a-f]{64}\$ ]]"
check ".env mode 600" test "$(stat -c %a "$D/.env")" = 600
check "dir mode 700" test "$(stat -c %a "$D")" = 700
check "nginx uses wildcard cert path" grep -q "ssl_certificate $LIVE/example.com/fullchain.pem;" "$D/nginx/gateway-api.conf"
check "nginx uses wildcard key path" grep -q "ssl_certificate_key $LIVE/example.com/privkey.pem;" "$D/nginx/gateway-api.conf"
check "nginx server_name" grep -q "server_name $DOMAIN;" "$D/nginx/gateway-api.conf"
check "nginx has no CHANGE_ME" bash -c "! grep -q CHANGE_ME '$D/nginx/gateway-api.conf'"
check "compose up never called" bash -c "! grep -q 'docker compose up' '$STUB_LOG'"
check "compose config validated" grep -q "docker compose config -q" "$STUB_LOG"
check "dev warning shown" grep -qi "TESTING ONLY" "$T/out1"
check "password not echoed" bash -c "! grep -q '$(val "$D" POSTGRES_PASSWORD)' '$T/out1'"
check "summary has next steps" grep -q "docker compose up -d" "$T/out1"

# ---- 2. rerun: refuses without --force, keeps .env with --force
check "rerun without --force refused" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$D' --api-domain $DOMAIN --yes </dev/null"
pw="$(val "$D" POSTGRES_PASSWORD)"
echo "EXTRA_MARK=1" >>"$D/.env"
run --channel dev --dir "$D" --api-domain "$DOMAIN" --yes --force >"$T/out2" 2>&1 </dev/null || { cat "$T/out2"; fail "force rerun"; }
check ".env kept on --force" test "$(val "$D" POSTGRES_PASSWORD)" = "$pw"
check ".env custom line kept" grep -q '^EXTRA_MARK=1$' "$D/.env"
check "summary reports kept .env" grep -q "kept" "$T/out2"

# ---- 3. dry run writes nothing
D3="$T/inst3"
run --channel dev --dir "$D3" --api-domain "$DOMAIN" --yes --dry-run >"$T/out3" 2>&1 </dev/null || fail "dry-run runs"
check "dry-run creates nothing" test ! -e "$D3"
check "dry-run reports" grep -q "DRY RUN" "$T/out3"

# ---- 4. invalid domains / missing domain
for bad in 'bad_domain.example.com' 'a;b.example.com' 'example' '-x.example.com' '*.example.com' 'x.example.com/../a'; do
  check "invalid domain rejected: $bad" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$T/inst4' --api-domain '$bad' --yes </dev/null"
done
check "missing domain fails with --yes" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$T/inst4' --yes </dev/null"
check "nothing created for invalid input" test ! -e "$T/inst4"

# ---- 5. wildcard matches exactly one label (no certbot: file scan only)
D5="$T/inst5"
run --channel dev --dir "$D5" --api-domain a.b.example.com --yes >"$T/out5" 2>&1 </dev/null || { cat "$T/out5"; fail "install a.b"; }
check "a.b.example.com not covered by *.example.com" grep -q "CHANGE_ME" "$D5/nginx/gateway-api.conf"
check "certificate reported as not found" grep -q "certificate:   not found" "$T/out5"
check "cert instructions printed" grep -q "certbot certonly" "$T/out5"
D5b="$T/inst5b"
run --channel dev --dir "$D5b" --api-domain example.com --yes >"$T/out5b" 2>&1 </dev/null || fail "install apex"
check "apex matched by exact SAN (file scan, no certbot)" grep -q "ssl_certificate $LIVE/example.com/fullchain.pem;" "$D5b/nginx/gateway-api.conf"

# ---- 6. expired certificate is skipped
D6="$T/inst6"
GATEWAY_INSTALL_CERT_GLOBS="$LIVE/expired/fullchain.pem" PATH="$STUBS:$PATH" bash "$INSTALL" --remnawave-dir "$T/remnawave" --channel dev --dir "$D6" --api-domain "$DOMAIN" --yes >"$T/out6" 2>&1 </dev/null || fail "install expired"
check "expired certificate skipped" grep -q "CHANGE_ME" "$D6/nginx/gateway-api.conf"

# ---- 7. release channel: verified, pinned image; fallback to dev; checksum tamper
D7="$T/inst7"
run --dir "$D7" --api-domain "$DOMAIN" --yes >"$T/out7" 2>&1 </dev/null || { cat "$T/out7"; fail "release install"; }
check "release image pinned from bundle" test "$(val "$D7" GATEWAY_IMAGE)" = "ghcr.io/tr1gl1de/remnawave-subscription-gateway:9.9.9"
D8="$T/inst8"
NO_RELEASE=1 run --dir "$D8" --api-domain "$DOMAIN" --yes >"$T/out8" 2>&1 </dev/null || { cat "$T/out8"; fail "fallback install"; }
check "falls back to dev when no release" test "$(val "$D8" GATEWAY_IMAGE)" = "ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev"
check "fallback warns" grep -qi "no release found" "$T/out8"
check "explicit --channel release does not fall back" bash -c "! NO_RELEASE=1 PATH='$STUBS:$PATH' bash '$INSTALL' --channel release --dir '$T/inst9' --api-domain $DOMAIN --yes </dev/null"
echo "tampered" >>"$FIX/release/docker-compose.yml"
check "checksum mismatch aborts" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --dir '$T/inst10' --api-domain $DOMAIN --yes </dev/null"
check "nothing installed after checksum failure" test ! -e "$T/inst10"
cp "$ROOT/deploy/docker-compose.yml" "$FIX/release/docker-compose.yml"   # undo the tampering for later sections

# ---- 8. fail-closed
D11="$T/inst11"
run --channel dev --dir "$D11" --api-domain "$DOMAIN" --yes --fail-closed >/dev/null 2>&1 </dev/null || fail "fail-closed install"
check "--fail-closed sets false" test "$(val "$D11" FAIL_OPEN_ENABLED)" = false

# ---- 9. certificate issuance
issue_run() { # extra env via caller; args...
  PATH="$STUBS:$CERTBOT_DIR:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$T/none/*.pem" CERTBOT_EMPTY=1 \
    bash "$INSTALL" --lang en --channel dev --api-domain new.example.org --yes "$@" </dev/null
}
: >"$STUB_LOG"
issue_run --dir "$T/i1" --issue-cert --email admin@example.org >"$T/o_i1" 2>&1 || { cat "$T/o_i1"; fail "issue run"; }
check "standalone issuance when port 80 free" grep -q "certbot --standalone certonly -d new.example.org --non-interactive --agree-tos -m admin@example.org" "$STUB_LOG"
check "issued cert paths in nginx config" grep -q "ssl_certificate $T/le-live/new.example.org/fullchain.pem;" "$T/i1/nginx/gateway-api.conf"
check "summary says issued" grep -q "issued now" "$T/o_i1"
check "no private key content printed" bash -c "! grep -q 'PRIVATE KEY' '$T/o_i1'"

: >"$STUB_LOG"
SS_BUSY=1 issue_run --dir "$T/i2" --issue-cert --email admin@example.org >"$T/o_i2" 2>&1 || fail "busy run"
check "port 80 busy without --webroot: no issuance" bash -c "! grep -q certonly '$STUB_LOG'"
check "port 80 busy: instructions shown" grep -q -- "--webroot PATH" "$T/o_i2"
check "port 80 busy: placeholder cert path" grep -q CHANGE_ME "$T/i2/nginx/gateway-api.conf"

mkdir -p "$T/webroot"
: >"$STUB_LOG"
SS_BUSY=1 issue_run --dir "$T/i3" --issue-cert --email admin@example.org --webroot "$T/webroot" --staging >"$T/o_i3" 2>&1 || fail "webroot run"
check "webroot issuance with staging passthrough" grep -q "certbot --webroot -w $T/webroot certonly .* --staging" "$STUB_LOG"

: >"$STUB_LOG"
GETENT_ADDR=203.0.113.99 issue_run --dir "$T/i4" --issue-cert --email admin@example.org >"$T/o_i4" 2>&1 || fail "dns mismatch run"
check "DNS mismatch declined by default" bash -c "! grep -q certonly '$STUB_LOG'"
check "DNS mismatch warned" grep -q "not an address of this server" "$T/o_i4"

: >"$STUB_LOG"
issue_run --dir "$T/i5" >"$T/o_i5" 2>&1 || fail "yes without flag run"
check "--yes without --issue-cert: no issuance" bash -c "! grep -q certonly '$STUB_LOG'"
: >"$STUB_LOG"
issue_run --dir "$T/i6" --issue-cert --no-issue-cert >/dev/null 2>&1 && fail "conflicting flags accepted"
issue_run --dir "$T/i7" --issue-cert >"$T/o_i7" 2>&1 || fail "no email run"
check "--issue-cert without --email non-interactive: skipped" bash -c "! grep -q certonly '$STUB_LOG'"

: >"$STUB_LOG"
run_certbot --channel dev --dir "$T/i8" --api-domain "$DOMAIN" --yes --issue-cert --email admin@example.org >/dev/null 2>&1 </dev/null || fail "existing cert run"
check "existing wildcard found: no issuance" bash -c "! grep -q certonly '$STUB_LOG'"

: >"$STUB_LOG"
run_certbot --channel dev --dir "$T/i9" --api-domain "$DOMAIN" --yes --dry-run >/dev/null 2>&1 </dev/null || fail "dry run cert"
check "dry-run never issues" bash -c "! grep -q certonly '$STUB_LOG'"

# Interactive offer through a pty, when `script` is available.
# Input: language choice (1 = Русский, 2 = English), then the answer to the issuance offer.
pty() { # input env-assignments... -- install args...
  local input="$1"; shift
  local envs=()
  while [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
  printf '%b' "$input" | env "${envs[@]}" PATH="$STUBS:$CERTBOT_DIR:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$T/none/*.pem" CERTBOT_EMPTY=1 \
    script -qec "bash '$INSTALL' --channel dev --api-domain new.example.org --email admin@example.org $*" /dev/null 2>&1 || true
}
if command -v script >/dev/null 2>&1; then
  : >"$STUB_LOG"
  pty '1\ny\n' TERM=xterm LANG=C -- --dir "$T/i10" >"$T/o_i10"
  check "interactive offer accepted with y (ru)" grep -q "certbot --standalone certonly -d new.example.org" "$STUB_LOG"
  check "interactive prompt text in Russian" grep -q "Выпустить сертификат" "$T/o_i10"
  check "pty: language choice shown" grep -q "1) Русский" "$T/o_i10"
  check "pty: colors present on a terminal" grep -q $'\033\\[' "$T/o_i10"
  check "pty: Russian summary" grep -q "Что дальше" "$T/o_i10"
  check "pty: Russian step header" grep -q "1/6 Проверка окружения" "$T/o_i10"

  : >"$STUB_LOG"
  pty '2\nд\n' TERM=xterm LANG=ru_RU.UTF-8 -- --dir "$T/i11" >"$T/o_i11"
  check "interactive offer accepted with д (en)" grep -q "certbot --standalone certonly -d new.example.org" "$STUB_LOG"
  check "pty: English prompt after choosing 2" grep -q "Issue a Let's Encrypt certificate" "$T/o_i11"

  : >"$STUB_LOG"
  pty '\nда\n' TERM=xterm LANG=ru_RU.UTF-8 -- --dir "$T/i12" >"$T/o_i12"
  check "Enter accepts locale default (ru), да accepted" grep -q "Выпустить сертификат" "$T/o_i12"
  check "да starts issuance" grep -q "certbot --standalone certonly" "$STUB_LOG"

  pty '2\nn\n' TERM=xterm LANG=C NO_COLOR=1 -- --dir "$T/i13" >"$T/o_i13"
  check "pty: NO_COLOR disables colors" bash -c "! grep -q $'\033' '$T/o_i13'"
  check "pty: NO_COLOR still prints output" grep -q "Next steps" "$T/o_i13"
  pty '2\nn\n' TERM=xterm LANG=C -- --no-color --dir "$T/i14" >"$T/o_i14"
  check "pty: --no-color disables colors" bash -c "! grep -q $'\033' '$T/o_i14'"
  pty '2\nn\n' TERM=dumb LANG=C -- --dir "$T/i15" >"$T/o_i15"
  check "pty: TERM=dumb disables colors" bash -c "! grep -q $'\033' '$T/o_i15'"
  pty '2\nn\n' TERM=xterm LANG=C -- --lang ru --dir "$T/i16" >"$T/o_i16"
  check "pty: --lang skips the language choice" bash -c "! grep -q 'Language' '$T/o_i16'"
fi

# ---- 10. language and colors (non-interactive)
D20="$T/inst20"
run --channel dev --dir "$D20" --api-domain "$DOMAIN" --yes --lang ru >"$T/o_ru" 2>&1 </dev/null || { cat "$T/o_ru"; fail "ru install"; }
check "--lang ru: Russian summary" grep -q "Установлено в $D20 (не запущено)" "$T/o_ru"
check "--lang ru: Russian next steps" grep -q "Что дальше:" "$T/o_ru"
check "--lang ru: Russian sections" grep -q "6/6 Готово" "$T/o_ru"
check "--lang ru: no English summary" bash -c "! grep -q 'Next steps' '$T/o_ru'"
D21="$T/inst21"
run --channel dev --dir "$D21" --api-domain "$DOMAIN" --yes --lang en >"$T/o_en" 2>&1 </dev/null || fail "en install"
check "--lang en: English summary" grep -q "Installed into $D21 (not started)." "$T/o_en"
check "--lang en: English sections" grep -q "6/6 Done" "$T/o_en"
check "--lang en: no Russian text" bash -c "! grep -qP '[А-Яа-я]' '$T/o_en'"
check "--lang=ru form accepted" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang=ru --channel dev --dir '$T/inst22' --api-domain $DOMAIN --yes </dev/null 2>&1 | grep -q 'Что дальше'"
check "locale default: LANG=ru_RU.UTF-8 non-TTY gives Russian" bash -c "LC_ALL= LANG=ru_RU.UTF-8 PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$T/inst23' --api-domain $DOMAIN --yes </dev/null 2>&1 | grep -q 'Что дальше'"
check "locale default: LANG=C non-TTY gives English" bash -c "LC_ALL= LANG=C PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$T/inst24' --api-domain $DOMAIN --yes </dev/null 2>&1 | grep -q 'Next steps'"
check "LC_ALL wins over LANG" bash -c "LC_ALL=ru_RU.UTF-8 LANG=en_US.UTF-8 PATH='$STUBS:$PATH' bash '$INSTALL' --channel dev --dir '$T/inst25' --api-domain $DOMAIN --yes </dev/null 2>&1 | grep -q 'Что дальше'"
check "invalid --lang rejected" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang de --channel dev --dir '$T/inst26' --api-domain $DOMAIN --yes </dev/null"
check "invalid --lang creates nothing" test ! -e "$T/inst26"
check "--lang without value rejected" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang </dev/null"
check "--help in Russian" bash -c "bash '$INSTALL' --lang ru --help | grep -q 'Использование:'"
check "--help in English" bash -c "bash '$INSTALL' --lang en --help | grep -q 'Usage:'"
check "--help documents --lang and --no-color" bash -c "bash '$INSTALL' --lang en --help | grep -q -- '--no-color'"
check "error message in Russian" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang ru --yes </dev/null 2>&1 | grep -q 'ОШИБКА: нужен домен'"
check "error message in English" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --yes </dev/null 2>&1 | grep -q 'ERROR: management API domain is required'"
check "warning in Russian (dev channel)" bash -c "grep -q 'ВНИМАНИЕ: КАНАЛ DEV' '$T/o_ru'"
for f in out1 out2 out5 out7 o_ru o_en o_i1 o_i2 o_i4; do
  check "no ANSI escapes in non-TTY output: $f" bash -c "! grep -q $'\033' '$T/$f'"
done
D27="$T/inst27"
run --channel dev --dir "$D27" --api-domain "$DOMAIN" --yes --dry-run --lang ru >"$T/o_dry_ru" 2>&1 </dev/null || fail "ru dry run"
check "dry run in Russian" grep -q "ПРОБНЫЙ ЗАПУСК" "$T/o_dry_ru"
check "no stray msg keys in output" bash -c "! grep -hE '^(step_|ok_|err_|warn_|dry_|ns_|k_)[a-z_0-9]*\$' '$T/o_ru' '$T/o_en' '$T/o_dry_ru'"


# ---- 11. --upgrade
IMG_OLD="ghcr.io/tr1gl1de/remnawave-subscription-gateway:0.1.0"
IMG_NEW="ghcr.io/tr1gl1de/remnawave-subscription-gateway:9.9.9"
set_line() { sed -i "s|^$2=.*|$2=$3|" "$1/.env"; } # dir key value
mk_old_install() { # dir: a previously installed stack with custom values and two keys missing from .env
  run --channel dev --dir "$1" --api-domain "$DOMAIN" --yes >/dev/null 2>&1 </dev/null
  set_line "$1" GATEWAY_IMAGE "$IMG_OLD"
  set_line "$1" REMNAWAVE_SUBSCRIPTION_URL "http://custom-sub:4000"
  grep -v -e '^FAIL_OPEN_ENABLED=' -e '^SUBSCRIPTION_PATH_PREFIX=' "$1/.env" >"$1/.env.tmp"
  mv "$1/.env.tmp" "$1/.env"
  printf 'MY_CUSTOM_KEY=keep me # not in example\n' >>"$1/.env"
  chmod 600 "$1/.env"
  echo '# user edited compose' >>"$1/docker-compose.yml"
}
only_image_changed() { # before after: every other line is kept, in order, at the top of the new file
  local n
  n="$(grep -vc '^GATEWAY_IMAGE=' "$1")"
  diff <(grep -v '^GATEWAY_IMAGE=' "$1") <(grep -v '^GATEWAY_IMAGE=' "$2" | head -n "$n")
}
U="$T/up1"
mk_old_install "$U"
PW="$(val "$U" POSTGRES_PASSWORD)"
cp "$U/.env" "$T/up1.env.before"
: >"$STUB_LOG"
run --upgrade --dir "$U" --yes >"$T/o_up1" 2>&1 </dev/null || { cat "$T/o_up1"; fail "upgrade runs"; }
check "upgrade: image changed to the bundle's pinned value" test "$(val "$U" GATEWAY_IMAGE)" = "$IMG_NEW"
check "upgrade: password kept" test "$(val "$U" POSTGRES_PASSWORD)" = "$PW"
check "upgrade: custom value kept" test "$(val "$U" REMNAWAVE_SUBSCRIPTION_URL)" = "http://custom-sub:4000"
check "upgrade: unknown user key kept" grep -qx 'MY_CUSTOM_KEY=keep me # not in example' "$U/.env"
check "upgrade: only GATEWAY_IMAGE changed among existing lines" only_image_changed "$T/up1.env.before" "$U/.env"
check "upgrade: missing key appended with default" test "$(val "$U" FAIL_OPEN_ENABLED)" = "$(grep -m1 '^FAIL_OPEN_ENABLED=' "$ROOT/deploy/.env.example" | cut -d= -f2-)"
check "upgrade: second missing key appended" grep -q '^SUBSCRIPTION_PATH_PREFIX=' "$U/.env"
check "upgrade: marker comment present" grep -Eq '^# added by install.sh --upgrade [0-9]{8}T[0-9]{6}Z$' "$U/.env"
check "upgrade: added keys listed in summary" grep -q 'SUBSCRIPTION_PATH_PREFIX FAIL_OPEN_ENABLED' "$T/o_up1"
check "upgrade: compose replaced" bash -c "! grep -q 'user edited compose' '$U/docker-compose.yml'"
check "upgrade: compose backup keeps the old file" bash -c "grep -q 'user edited compose' '$U'/docker-compose.yml.bak-*"
check "upgrade: .env backup is the pre-upgrade .env" bash -c "cmp -s '$T/up1.env.before' '$U'/.env.bak-*"
check "upgrade: .env backup mode 600" bash -c "[ \"\$(stat -c %a '$U'/.env.bak-*)\" = 600 ]"
check "upgrade: .env mode 600" test "$(stat -c %a "$U/.env")" = 600
check "upgrade: compose backup mode 644" bash -c "[ \"\$(stat -c %a '$U'/docker-compose.yml.bak-*)\" = 644 ]"
check "upgrade: nginx file backed up" bash -c "ls '$U'/nginx/gateway-api.conf.bak-*"
check "upgrade: nginx file untouched" grep -q "server_name $DOMAIN;" "$U/nginx/gateway-api.conf"
check "upgrade: never starts or restarts" bash -c "! grep -Eq 'docker compose (up|restart|down|pull)' '$STUB_LOG'"
check "upgrade: summary old -> new image" grep -q "$IMG_OLD -> $IMG_NEW" "$T/o_up1"
check "upgrade: summary next steps" grep -q "docker compose pull && docker compose up -d" "$T/o_up1"
check "upgrade: summary readyz" grep -q "/readyz" "$T/o_up1"
check "upgrade: summary rollback" grep -q "cp -p .env.bak-" "$T/o_up1"
check "upgrade: summary links the docs" grep -q "docs/operate/upgrades.md" "$T/o_up1"
check "upgrade: no password in output" bash -c "! grep -q '$PW' '$T/o_up1'"
check "upgrade: no domain question" bash -c "! grep -qi 'API domain is required' '$T/o_up1'"
check "upgrade: no ANSI escapes in non-TTY output" bash -c "! grep -q $'\033' '$T/o_up1'"
check "upgrade: English output has no Russian" bash -c "! grep -qP '[А-Яа-я]' '$T/o_up1'"
check "upgrade: release checksums verified" grep -q "checksums verified" "$T/o_up1"

# idempotent: already on the target image
nbak="$(find "$U" -maxdepth 1 -name '*.bak-*' | wc -l)"
cp "$U/.env" "$T/up1.env.after"
run --upgrade --dir "$U" --yes >"$T/o_up2" 2>&1 </dev/null || fail "idempotent upgrade exits 0"
check "upgrade idempotent: says already on target" grep -q "Already on the target image" "$T/o_up2"
check "upgrade idempotent: .env unchanged" cmp -s "$T/up1.env.after" "$U/.env"
check "upgrade idempotent: no new backups" test "$(find "$U" -maxdepth 1 -name '*.bak-*' | wc -l)" = "$nbak"
sleep 1
run --upgrade --force --dir "$U" --yes >"$T/o_up3" 2>&1 </dev/null || fail "--force upgrade exits 0"
check "upgrade --force: new backups created" test "$(find "$U" -maxdepth 1 -name '*.bak-*' | wc -l)" -gt "$nbak"
check "upgrade --force: image stays on target" test "$(val "$U" GATEWAY_IMAGE)" = "$IMG_NEW"
check "upgrade --force: nothing more to add" bash -c "! grep -q 'keys added' '$T/o_up3'"

# refuses without an installation
check "upgrade refuses without an installation" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$T/nothing' --yes </dev/null"
check "upgrade refusal message is clear" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$T/nothing' --yes </dev/null 2>&1 | grep -q 'no installation found'"
check "upgrade refusal creates nothing" test ! -e "$T/nothing"
mkdir -p "$T/half"; echo x >"$T/half/docker-compose.yml"
check "upgrade refuses without .env" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --upgrade --dir '$T/half' --yes </dev/null"

# conflicts
check "--upgrade conflicts with --api-domain" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$U' --api-domain $DOMAIN </dev/null 2>&1 | grep -q 'cannot be combined with --api-domain'"
check "--upgrade conflicts with --issue-cert" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$U' --issue-cert </dev/null 2>&1 | grep -q 'cannot be combined with --issue-cert'"

# dry run writes nothing
U2="$T/up2"
mk_old_install "$U2"
cp "$U2/.env" "$T/up2.env.before"; cp "$U2/docker-compose.yml" "$T/up2.compose.before"
: >"$STUB_LOG"
run --upgrade --dry-run --dir "$U2" --yes >"$T/o_up_dry" 2>&1 </dev/null || { cat "$T/o_up_dry"; fail "upgrade dry run"; }
check "upgrade dry run: .env untouched" cmp -s "$T/up2.env.before" "$U2/.env"
check "upgrade dry run: compose untouched" cmp -s "$T/up2.compose.before" "$U2/docker-compose.yml"
check "upgrade dry run: no backups" test "$(find "$U2" -maxdepth 1 -name '*.bak-*' | wc -l)" = 0
check "upgrade dry run: nothing downloaded" bash -c "! grep -q '^curl' '$STUB_LOG'"
check "upgrade dry run: says so" grep -q "DRY RUN" "$T/o_up_dry"

# no automatic dev fallback in upgrade mode
U3="$T/up3"
mk_old_install "$U3"
check "upgrade: no release means failure, not a dev fallback" bash -c "! NO_RELEASE=1 PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$U3' --yes </dev/null"
check "upgrade: failed download leaves .env alone" test "$(val "$U3" GATEWAY_IMAGE)" = "$IMG_OLD"
check "upgrade: failed download makes no backups" test "$(find "$U3" -maxdepth 1 -name '*.bak-*' | wc -l)" = 0
# explicit dev channel: loud warning, :dev image
run --upgrade --channel dev --dir "$U3" --yes >"$T/o_up_dev" 2>&1 </dev/null || { cat "$T/o_up_dev"; fail "upgrade dev"; }
check "upgrade dev: image is :dev" test "$(val "$U3" GATEWAY_IMAGE)" = "ghcr.io/tr1gl1de/remnawave-subscription-gateway:dev"
check "upgrade dev: loud warning" grep -qi "TESTING ONLY" "$T/o_up_dev"
# pinned version
U4="$T/up4"
mk_old_install "$U4"
run --upgrade --version 9.9.9 --dir "$U4" --yes >"$T/o_up_ver" 2>&1 </dev/null || { cat "$T/o_up_ver"; fail "upgrade --version"; }
check "upgrade --version: pinned image" test "$(val "$U4" GATEWAY_IMAGE)" = "$IMG_NEW"
# tampered checksum
U5="$T/up5"
mk_old_install "$U5"
cp "$FIX/release/docker-compose.yml" "$T/compose.good"
echo '# tampered' >>"$FIX/release/docker-compose.yml"
check "upgrade: checksum mismatch aborts" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --dir '$U5' --yes </dev/null"
cp "$T/compose.good" "$FIX/release/docker-compose.yml"
check "upgrade: checksum mismatch changes nothing" test "$(val "$U5" GATEWAY_IMAGE)" = "$IMG_OLD"

# Russian output
U6="$T/up6"
mk_old_install "$U6"
run --upgrade --lang ru --dir "$U6" --yes >"$T/o_up_ru" 2>&1 </dev/null || { cat "$T/o_up_ru"; fail "upgrade ru"; }
check "upgrade ru: summary" grep -q "Обновлено в $U6 (ничего не запускалось и не перезапускалось)." "$T/o_up_ru"
check "upgrade ru: next steps and rollback" grep -q "Для отката верните две резервные копии" "$T/o_up_ru"
check "upgrade ru: migrations note" grep -q "миграции применяются автоматически" "$T/o_up_ru"
check "upgrade ru: steps" grep -q "4/4 Готово" "$T/o_up_ru"
check "upgrade ru: no English summary" bash -c "! grep -q 'Next steps' '$T/o_up_ru'"
check "upgrade ru: no ANSI escapes" bash -c "! grep -q $'\033' '$T/o_up_ru'"
run --upgrade --lang ru --dir "$T/nothing" --yes >"$T/o_up_ru_err" 2>&1 </dev/null || true
check "upgrade ru: refusal in Russian" grep -q "ОШИБКА: в $T/nothing не найдена установка" "$T/o_up_ru_err"
check "upgrade: no stray msg keys" bash -c "! grep -hE '^(u_|ok_up|k_|err_up|info_up|sum_up|dry_up)[a-z_0-9]*\$' '$T/o_up1' '$T/o_up_ru' '$T/o_up_dry'"
check "--help documents --upgrade (en)" bash -c "bash '$INSTALL' --lang en --help | grep -q -- '--upgrade'"
check "--help documents --upgrade (ru)" bash -c "bash '$INSTALL' --lang ru --help | grep -q -- '--upgrade'"

# ---- 12. Remnawave Nginx (`upstream json` variant): prepare, switch, restore, rollback
BEFORE="$ROOT/examples/remnawave/upstream-json/before.conf"
AFTER="$ROOT/examples/remnawave/upstream-json/after.conf"
export READY_FILE="$T/gateway-ready"
ngx_fixture() { mkdir -p "$1"; cp "$BEFORE" "$1/nginx.conf"; chmod 640 "$1/nginx.conf"; }
inode() { stat -c %i "$1"; }
nbackups() { find "$1" -maxdepth 1 -name 'nginx.conf.pre-gateway-*' | wc -l; }

# install, non-interactive, no --switch-nginx: prepared only (fail-open, certificate mapped)
N1="$T/ngx1"; ngx_fixture "$N1"
: >"$STUB_LOG"; rm -f "$READY_FILE"
NGINX_CONF="$N1/nginx.conf" NGINX_SSL="$LIVE" run --channel dev --dir "$T/n1" --api-domain "$DOMAIN" --yes >"$T/o_n1" 2>&1 </dev/null || { cat "$T/o_n1"; fail "nginx prepare install"; }
check "nginx: prepared config equals after.conf byte-for-byte" cmp "$T/n1/nginx/remnawave-nginx.conf.gateway" "$AFTER"
check "nginx: diff written" grep -q '^+    server 127.0.0.1:3020 max_fails=1 fail_timeout=5s;$' "$T/n1/nginx/remnawave-nginx.diff"
check "nginx: original untouched without --switch-nginx" cmp "$N1/nginx.conf" "$BEFORE"
check "nginx: no backup without a switch" test "$(nbackups "$N1")" = 0
check "nginx: no nginx -t / reload without a switch" bash -c "! grep -q 'docker exec' '$STUB_LOG'"
check "nginx: gateway not started without a switch" bash -c "! grep -q 'docker compose up' '$STUB_LOG'"
check "nginx: summary gives the switch command" grep -q "sudo bash install.sh --switch-nginx --dir $T/n1" "$T/o_n1"
check "nginx: summary says prepared" grep -q "change prepared, not applied" "$T/o_n1"
check "nginx: step header" grep -q "5/6 Remnawave Nginx" "$T/o_n1"
check "nginx: no ANSI escapes in non-TTY output" bash -c "! grep -q $'\033' '$T/o_n1'"
check "nginx: no record before a switch" test ! -e "$T/n1/.nginx-backup"

# --switch-nginx on the existing installation, non-interactive: backup, in-place write, nginx -t, reload
ino="$(inode "$N1/nginx.conf")"
: >"$STUB_LOG"; touch "$READY_FILE"
NGINX_CONF="$N1/nginx.conf" NGINX_SSL="$LIVE" NGINX_T_SNAPSHOT="$T/n1.tested" \
  run --switch-nginx --dir "$T/n1" --yes >"$T/o_n1s" 2>&1 </dev/null || { cat "$T/o_n1s"; fail "nginx switch"; }
check "switch: config replaced with after.conf" cmp "$N1/nginx.conf" "$AFTER"
check "switch: inode preserved (bind mount keeps the file)" test "$(inode "$N1/nginx.conf")" = "$ino"
check "switch: mode preserved" test "$(stat -c %a "$N1/nginx.conf")" = 640
check "switch: one backup" test "$(nbackups "$N1")" = 1
check "switch: backup is the original" bash -c "cmp '$N1'/nginx.conf.pre-gateway-* '$BEFORE'"
check "switch: nginx -t saw the new config" cmp "$T/n1.tested" "$AFTER"
check "switch: nginx -t then reload" bash -c "grep 'docker exec' '$STUB_LOG' | tr '\n' '|' | grep -q '^docker exec remnawave-nginx nginx -t|docker exec remnawave-nginx nginx -s reload|$'"
check "switch: record has original, backup, container" bash -c "grep -q '^ORIGINAL=$N1/nginx.conf$' '$T/n1/.nginx-backup' && grep -q '^BACKUP=$N1/nginx.conf.pre-gateway-' '$T/n1/.nginx-backup' && grep -q '^CONTAINER=remnawave-nginx$' '$T/n1/.nginx-backup'"
check "switch: record mode 600" test "$(stat -c %a "$T/n1/.nginx-backup")" = 600
check "switch: no domain question, gateway not restarted" bash -c "! grep -q 'docker compose up' '$STUB_LOG'"
check "switch: prints the check command" grep -q "https://sub.example.com/sub/<shortUuid>" "$T/o_n1s"
check "switch: prints the rollback command" grep -q "sudo bash install.sh --rollback-nginx --dir $T/n1" "$T/o_n1s"

# second run: already applied, nothing changes
: >"$STUB_LOG"
NGINX_CONF="$N1/nginx.conf" NGINX_SSL="$LIVE" run --switch-nginx --dir "$T/n1" --yes >"$T/o_n1a" 2>&1 </dev/null || { cat "$T/o_n1a"; fail "already applied run"; }
check "already applied: says so" grep -q "already switched to the gateway" "$T/o_n1a"
check "already applied: file unchanged" cmp "$N1/nginx.conf" "$AFTER"
check "already applied: no new backup" test "$(nbackups "$N1")" = 1
check "already applied: no nginx -t / reload" bash -c "! grep -q 'docker exec' '$STUB_LOG'"

# switch again after a manual revert with an edit: a new backup, but the rollback target stays the first one
first_bak="$(grep '^BACKUP=' "$T/n1/.nginx-backup" | cut -d= -f2-)"
{ cat "$BEFORE"; echo "# edited by hand"; } >"$N1/nginx.conf"
sleep 1
NGINX_CONF="$N1/nginx.conf" NGINX_SSL="$LIVE" run --switch-nginx --dir "$T/n1" --yes >"$T/o_n1b" 2>&1 </dev/null || { cat "$T/o_n1b"; fail "second switch"; }
check "second switch: two backups" test "$(nbackups "$N1")" = 2
check "second switch: record keeps the first backup" grep -q "^BACKUP=$first_bak$" "$T/n1/.nginx-backup"
check "second switch: says it keeps the first" grep -q "keeps restoring the first one" "$T/o_n1b"

# rollback: restores the first pre-script backup byte-for-byte, nginx -t, reload
check "rollback without --yes and without a terminal refused" bash -c "! NGINX_CONF='$N1/nginx.conf' PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --rollback-nginx --dir '$T/n1' </dev/null"
check "refused rollback changes nothing" grep -q 'edited by hand' "$N1/nginx.conf"
ino="$(inode "$N1/nginx.conf")"
: >"$STUB_LOG"
NGINX_CONF="$N1/nginx.conf" run --rollback-nginx --dir "$T/n1" --yes >"$T/o_rb" 2>&1 </dev/null || { cat "$T/o_rb"; fail "rollback"; }
check "rollback: first pre-script config restored byte-for-byte" cmp "$N1/nginx.conf" "$BEFORE"
check "rollback: inode preserved" test "$(inode "$N1/nginx.conf")" = "$ino"
check "rollback: nginx -t then reload" bash -c "grep 'docker exec' '$STUB_LOG' | tr '\n' '|' | grep -q '^docker exec remnawave-nginx nginx -t|docker exec remnawave-nginx nginx -s reload|$'"
check "rollback: gateway not stopped" bash -c "! grep -Eq 'docker compose (down|stop)' '$STUB_LOG'"
check "rollback: record archived" bash -c "[ ! -e '$T/n1/.nginx-backup' ] && ls '$T/n1'/.nginx-backup.rolled-back-*"
check "rollback with no record: clear error" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --rollback-nginx --dir '$T/n1' --yes </dev/null 2>&1 | grep -q 'no Nginx backup record'"
check "rollback with no record: non-zero exit" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --rollback-nginx --dir '$T/n1' --yes </dev/null"

# nginx -t fails: the original comes back byte-for-byte, exit non-zero, no reload
N2="$T/ngx2"; ngx_fixture "$N2"
run --channel dev --dir "$T/n2" --api-domain "$DOMAIN" --yes --no-switch-nginx >/dev/null 2>&1 </dev/null || fail "n2 install"
ino="$(inode "$N2/nginx.conf")"
: >"$STUB_LOG"; touch "$READY_FILE"
rc=0; NGINX_CONF="$N2/nginx.conf" NGINX_SSL="$LIVE" NGINX_T_FAIL=1 run --switch-nginx --dir "$T/n2" --yes >"$T/o_n2" 2>&1 </dev/null || rc=$?
check "nginx -t failure: non-zero exit" test "$rc" -ne 0
check "nginx -t failure: original restored byte-for-byte" cmp "$N2/nginx.conf" "$BEFORE"
check "nginx -t failure: inode preserved" test "$(inode "$N2/nginx.conf")" = "$ino"
check "nginx -t failure: no reload" bash -c "! grep -q 'nginx -s reload' '$STUB_LOG'"
check "nginx -t failure: nginx output shown" grep -q "stub test failure" "$T/o_n2"
check "nginx -t failure: message" grep -q "was restored from" "$T/o_n2"

# rollback where nginx -t fails after the restore: reported loudly, file stays restored
rc=0; NGINX_CONF="$N2/nginx.conf" NGINX_T_FAIL=1 run --rollback-nginx --dir "$T/n2" --yes >"$T/o_rb2" 2>&1 </dev/null || rc=$?
check "rollback, nothing to do: original already equals the backup" grep -q "nothing to roll back" "$T/o_rb2"

# gateway not ready: Nginx untouched (compose up is tried with --switch-nginx, readiness never comes)
N3="$T/ngx3"; ngx_fixture "$N3"
run --channel dev --dir "$T/n3" --api-domain "$DOMAIN" --yes >/dev/null 2>&1 </dev/null || fail "n3 install"
: >"$STUB_LOG"; rm -f "$READY_FILE"
rc=0; NGINX_CONF="$N3/nginx.conf" NGINX_SSL="$LIVE" GATEWAY_INSTALL_READY_WAIT=1 run --switch-nginx --dir "$T/n3" --yes >"$T/o_n3" 2>&1 </dev/null || rc=$?
check "not ready: non-zero exit" test "$rc" -ne 0
check "not ready: Nginx config untouched" cmp "$N3/nginx.conf" "$BEFORE"
check "not ready: no backup" test "$(nbackups "$N3")" = 0
check "not ready: no nginx -t / reload" bash -c "! grep -q 'docker exec' '$STUB_LOG'"
check "not ready: start was attempted" grep -q "docker compose up -d" "$STUB_LOG"
check "not ready: message" grep -q "Nginx is left as is" "$T/o_n3"
# the same, but the stack becomes ready after compose up
: >"$STUB_LOG"
NGINX_CONF="$N3/nginx.conf" NGINX_SSL="$LIVE" UP_MAKES_READY=1 GATEWAY_INSTALL_READY_WAIT=3 run --switch-nginx --dir "$T/n3" --yes >"$T/o_n3b" 2>&1 </dev/null || { cat "$T/o_n3b"; fail "switch after start"; }
check "started then ready: switched" cmp "$N3/nginx.conf" "$AFTER"
# rollback where nginx -t fails after the restore: loud, non-zero, the file stays restored, no reload
: >"$STUB_LOG"
rc=0; NGINX_CONF="$N3/nginx.conf" NGINX_T_FAIL=1 run --rollback-nginx --dir "$T/n3" --yes >"$T/o_rb3" 2>&1 </dev/null || rc=$?
check "rollback nginx -t failure: non-zero exit" test "$rc" -ne 0
check "rollback nginx -t failure: loud message" grep -q "nginx -t FAILED after the restore" "$T/o_rb3"
check "rollback nginx -t failure: file stays restored" cmp "$N3/nginx.conf" "$BEFORE"
check "rollback nginx -t failure: no reload" bash -c "! grep -q 'nginx -s reload' '$STUB_LOG'"

# fail-closed (FAIL_OPEN_ENABLED=false)
N4="$T/ngx4"; ngx_fixture "$N4"
NGINX_CONF="$N4/nginx.conf" NGINX_SSL="$LIVE" run --channel dev --dir "$T/n4" --api-domain "$DOMAIN" --yes --fail-closed >"$T/o_n4" 2>&1 </dev/null || fail "fail-closed nginx install"
P4="$T/n4/nginx/remnawave-nginx.conf.gateway"
check "fail-closed: no backup server" bash -c "! grep -q '127.0.0.1:3010 backup' '$P4'"
check "fail-closed: proxy_next_upstream off" grep -q '^        proxy_next_upstream off;$' "$P4"
check "fail-closed: no retry" bash -c "! grep -Eq 'proxy_next_upstream (error|tries)|proxy_next_upstream_tries' '$P4'"
check "fail-closed: otherwise the same as after.conf" bash -c "diff '$AFTER' '$P4' | grep '^[<>]' | grep -vE 'backup|fail-open|fail-closed|proxy_next_upstream' | grep -q . && exit 1 || exit 0"

# certificate not under a mount of the Nginx container: no API block, warning, reference file kept
N5="$T/ngx5"; ngx_fixture "$N5"
NGINX_CONF="$N5/nginx.conf" run --channel dev --dir "$T/n5" --api-domain "$DOMAIN" --yes >"$T/o_n5" 2>&1 </dev/null || fail "unmapped cert install"
check "unmapped cert: warning" grep -q "is not visible inside the Nginx container" "$T/o_n5"
check "unmapped cert: no API server block" bash -c "! grep -q 'server_name $DOMAIN' '$T/n5/nginx/remnawave-nginx.conf.gateway'"
check "unmapped cert: subscription part still prepared" grep -q '127.0.0.1:3020' "$T/n5/nginx/remnawave-nginx.conf.gateway"
check "unmapped cert: reference file kept" grep -q "server_name $DOMAIN;" "$T/n5/nginx/gateway-api.conf"
check "unmapped cert: summary points to the reference file" grep -q "add it by hand" "$T/o_n5"
check "unmapped cert: equals after.conf without the API block" bash -c "diff <(sed '/^# remnawave-subscription-gateway: management API/,/^}$/d' '$AFTER' | cat -s) <(cat -s '$T/n5/nginx/remnawave-nginx.conf.gateway')"

# certificate mounted elsewhere than the subscription one: own ssl lines with the container path
N5b="$T/ngx5b"; ngx_fixture "$N5b"
NGINX_CONF="$N5b/nginx.conf" NGINX_SSL="$LIVE" NGINX_SSL_DST=/etc/letsencrypt/live run --channel dev --dir "$T/n5b" --api-domain "$DOMAIN" --yes >"$T/o_n5b" 2>&1 </dev/null || fail "other mount install"
P5b="$T/n5b/nginx/remnawave-nginx.conf.gateway"
check "other mount: API block uses the container path" grep -q '^    ssl_certificate "/etc/letsencrypt/live/example.com/fullchain.pem";$' "$P5b"
check "other mount: key path" grep -q '^    ssl_certificate_key "/etc/letsencrypt/live/example.com/privkey.pem";$' "$P5b"
check "other mount: subscription block keeps its own certificate" test "$(grep -c '/etc/nginx/ssl/example.com/fullchain.pem' "$P5b")" = 2

# unrecognized structure: nothing written, docs pointer
N6="$T/ngx6"; ngx_fixture "$N6"
sed -i 's|^    server 127.0.0.1:3010;$|    server 127.0.0.1:3010;\n    server 127.0.0.1:3011;|' "$N6/nginx.conf"
cp "$N6/nginx.conf" "$T/n6.orig"
NGINX_CONF="$N6/nginx.conf" NGINX_SSL="$LIVE" run --channel dev --dir "$T/n6" --api-domain "$DOMAIN" --yes >"$T/o_n6" 2>&1 </dev/null || fail "unrecognized install"
check "unrecognized: nothing prepared" test ! -e "$T/n6/nginx/remnawave-nginx.conf.gateway"
check "unrecognized: no diff" test ! -e "$T/n6/nginx/remnawave-nginx.diff"
check "unrecognized: original untouched" cmp "$N6/nginx.conf" "$T/n6.orig"
check "unrecognized: docs pointer" grep -q "docs/install/docker-compose.md#remnawave-nginx" "$T/o_n6"
check "unrecognized: reason shown" grep -q "upstream json is not exactly" "$T/o_n6"
check "unrecognized: manual next step" grep -q "Configure Nginx yourself" "$T/o_n6"
rc=0; NGINX_CONF="$N6/nginx.conf" run --switch-nginx --dir "$T/n6" --yes >/dev/null 2>&1 </dev/null || rc=$?
check "unrecognized: --switch-nginx exits non-zero and changes nothing" bash -c "[ $rc -ne 0 ] && cmp -s '$N6/nginx.conf' '$T/n6.orig'"
for mut in 's|proxy_intercept_errors on;|proxy_intercept_errors off;|' 's|^        error_page .*$||' 's|location / {|location /sub/ {|' 's|proxy_send_timeout 60s;|proxy_send_timeout 60s;\n        proxy_next_upstream off;|'; do
  ngx_fixture "$T/ngx7"; sed -i "$mut" "$T/ngx7/nginx.conf"
  NGINX_CONF="$T/ngx7/nginx.conf" run --channel dev --dir "$T/n7" --api-domain "$DOMAIN" --yes --force >"$T/o_n7" 2>&1 </dev/null || true
  check "unrecognized ($mut): nothing prepared" test ! -e "$T/n7/nginx/remnawave-nginx.conf.gateway"
  rm -rf "$T/n7"
done

# Nginx container not on the host network: refused
N8="$T/ngx8"; ngx_fixture "$N8"
NGINX_CONF="$N8/nginx.conf" NGINX_NETMODE=bridge run --channel dev --dir "$T/n8" --api-domain "$DOMAIN" --yes >"$T/o_n8" 2>&1 </dev/null || fail "bridge install"
check "bridge network: refused with a message" grep -q "does not use the host network" "$T/o_n8"
check "bridge network: nothing prepared" test ! -e "$T/n8/nginx/remnawave-nginx.conf.gateway"

# dry run: read-only, shows the change
N9="$T/ngx9"; ngx_fixture "$N9"
NGINX_CONF="$N9/nginx.conf" NGINX_SSL="$LIVE" run --channel dev --dir "$T/n9" --api-domain "$DOMAIN" --yes --dry-run >"$T/o_n9" 2>&1 </dev/null || fail "nginx dry run"
check "dry run: nothing created" test ! -e "$T/n9"
check "dry run: original untouched" cmp "$N9/nginx.conf" "$BEFORE"
check "dry run: shows the diff" grep -q '^+    server 127.0.0.1:3010 backup;$' "$T/o_n9"

# Russian output
N10="$T/ngx10"; ngx_fixture "$N10"
NGINX_CONF="$N10/nginx.conf" NGINX_SSL="$LIVE" run --channel dev --dir "$T/n10" --api-domain "$DOMAIN" --yes --lang ru >"$T/o_n10" 2>&1 </dev/null || fail "ru nginx install"
check "ru: prepared message" grep -q "Изменения Nginx подготовлены" "$T/o_n10"
check "ru: switch next step" grep -q "Переключите Nginx Remnawave на шлюз" "$T/o_n10"
check "ru: no ANSI escapes" bash -c "! grep -q $'\033' '$T/o_n10'"
check "en: no Russian in nginx output" bash -c "! grep -qP '[А-Яа-я]' '$T/o_n1' '$T/o_n1s' '$T/o_rb'"
check "nginx: no stray msg keys" bash -c "! grep -hE '^[a-z]+_[a-z_0-9]*\$' '$T/o_n1' '$T/o_n1s' '$T/o_n10' '$T/o_rb'"

# option conflicts; --upgrade never touches Nginx
check "--switch-nginx conflicts with --no-switch-nginx" bash -c "! PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --switch-nginx --no-switch-nginx --dir '$T/n1' --yes </dev/null"
check "--upgrade conflicts with --switch-nginx" bash -c "PATH='$STUBS:$PATH' bash '$INSTALL' --lang en --upgrade --switch-nginx --dir '$T/n1' --yes </dev/null 2>&1 | grep -q 'cannot be combined with --switch-nginx'"
: >"$STUB_LOG"
NGINX_CONF="$N9/nginx.conf" NGINX_SSL="$LIVE" run --upgrade --force --dir "$T/n3" --yes >/dev/null 2>&1 </dev/null || fail "upgrade with nginx present"
check "upgrade: Nginx untouched" bash -c "! grep -Eq 'docker (exec|ps --format)' '$STUB_LOG'"
check "--help documents --switch-nginx and --rollback-nginx" bash -c "bash '$INSTALL' --lang en --help | grep -q -- '--rollback-nginx' && bash '$INSTALL' --lang ru --help | grep -q -- '--switch-nginx'"

# interactive (pty): default No keeps Nginx unchanged; y switches
if command -v script >/dev/null 2>&1; then
  N11="$T/ngx11"; ngx_fixture "$N11"; touch "$READY_FILE"
  : >"$STUB_LOG"
  printf '2\n\n' | env NGINX_CONF="$N11/nginx.conf" NGINX_SSL="$LIVE" TERM=xterm LANG=C PATH="$STUBS:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$LIVE/*/fullchain.pem" \
    script -qec "bash '$INSTALL' --channel dev --remnawave-dir '$T/remnawave' --api-domain $DOMAIN --dir '$T/n11'" /dev/null >"$T/o_n11" 2>&1 || true
  check "pty: switch question asked" grep -q "Switch the Remnawave Nginx to the gateway now? \[y/N\]" "$T/o_n11"
  check "pty: diff shown in color" grep -q $'\033\\[32m+    server 127.0.0.1:3020' "$T/o_n11"
  check "pty: Enter = No, Nginx untouched" cmp "$N11/nginx.conf" "$BEFORE"
  check "pty: Enter = No, no backup" test "$(nbackups "$N11")" = 0
  check "pty: Enter = No, prepared" test -f "$T/n11/nginx/remnawave-nginx.conf.gateway"

  : >"$STUB_LOG"
  printf 'y\n' | env NGINX_CONF="$N11/nginx.conf" NGINX_SSL="$LIVE" TERM=xterm LANG=C PATH="$STUBS:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$LIVE/*/fullchain.pem" \
    script -qec "bash '$INSTALL' --lang ru --remnawave-dir '$T/remnawave' --switch-nginx --dir '$T/n11'" /dev/null >"$T/o_n11y" 2>&1 || true
  check "pty: Russian question" grep -q "Переключить Nginx Remnawave на шлюз сейчас? \[y/N\]" "$T/o_n11y"
  check "pty: y switches" cmp "$N11/nginx.conf" "$AFTER"
  check "pty: y makes the backup first" bash -c "cmp '$N11'/nginx.conf.pre-gateway-* '$BEFORE'"
  check "pty: y reloads" grep -q "nginx -s reload" "$STUB_LOG"

  N12="$T/ngx12"; ngx_fixture "$N12"
  run --channel dev --dir "$T/n12" --api-domain "$DOMAIN" --yes >/dev/null 2>&1 </dev/null || fail "n12 install"
  printf 'n\n' | env NGINX_CONF="$N12/nginx.conf" NGINX_SSL="$LIVE" TERM=xterm LANG=C PATH="$STUBS:$PATH" GATEWAY_INSTALL_CERT_GLOBS="$LIVE/*/fullchain.pem" \
    script -qec "bash '$INSTALL' --lang en --remnawave-dir '$T/remnawave' --switch-nginx --dir '$T/n12'" /dev/null >"$T/o_n12" 2>&1 || true
  check "pty: n with --switch-nginx still keeps Nginx" cmp "$N12/nginx.conf" "$BEFORE"
fi

echo
if [ "$fails" -gt 0 ]; then echo "$fails test(s) failed"; exit 1; fi
echo "all install tests passed"
