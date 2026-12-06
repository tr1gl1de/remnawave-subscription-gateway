#!/usr/bin/env bash
# Remnawave Subscription Gateway installer: prepares a Docker Compose stack, does NOT start it.
#
#   curl -fsSLO https://github.com/tr1gl1de/remnawave-subscription-gateway/releases/latest/download/install.sh
#   less install.sh        # read it before you run it
#   sudo bash install.sh
#
# The only required input is the management API domain (asked if missing). Everything else is
# autodetected. Certificates and the Remnawave Nginx config are only read, never changed.
# Documentation: docs/install/docker-compose.md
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

TMP=""
cleanup() { if [ -n "$TMP" ]; then rm -rf "$TMP"; fi; return 0; }
trap cleanup EXIT

log() { printf '%s\n' "$*"; }
warn() { printf 'WARNING: %s\n' "$*" >&2; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

usage() {
  cat <<'USAGE'
Usage: sudo bash install.sh [options]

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
  --yes                 never prompt: use detected defaults, fail if the domain is missing
  --help                this text
USAGE
}

while [ $# -gt 0 ]; do
  opt="$1"; val=""
  case "$opt" in
    --*=*) val="${opt#*=}"; opt="${opt%%=*}"; shift ;;
    --dir|--api-domain|--channel|--version|--remnawave-dir|--email|--webroot)
      [ $# -ge 2 ] || die "$opt needs a value"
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
    --yes|-y) YES=1 ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; die "unknown option: $opt" ;;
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

case "$CHANNEL" in ""|release|dev) ;; *) die "--channel must be release or dev" ;; esac
if [ -n "$VERSION" ]; then
  [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "--version must look like 1.2.3"
  [ "$CHANNEL" != dev ] || die "--version cannot be combined with --channel dev"
  CHANNEL=release
fi
EXPLICIT_CHANNEL="$CHANNEL"
[ -n "$CHANNEL" ] || CHANNEL=release
case "$DIR" in /*) ;; *) die "--dir must be an absolute path" ;; esac
[[ "$DIR" =~ ^/[A-Za-z0-9._/+@-]+$ ]] || die "--dir contains unsupported characters"

[ "$ISSUE_CERT" -eq 0 ] || [ "$NO_ISSUE" -eq 0 ] || die "--issue-cert and --no-issue-cert exclude each other"
[ -z "$EMAIL" ] || [[ "$EMAIL" =~ ^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$ ]] || die "invalid --email"
[ -z "$WEBROOT" ] || [[ "$WEBROOT" =~ ^/[A-Za-z0-9._/+@-]+$ ]] || die "--webroot must be an absolute path without special characters"

# ------------------------------------------------------------------ preflight
for tool in docker curl openssl sha256sum awk; do
  command -v "$tool" >/dev/null 2>&1 || die "required tool not found: $tool"
done
docker compose version >/dev/null 2>&1 || die "docker compose v2 is required (the 'docker compose' plugin)"
docker info >/dev/null 2>&1 || die "cannot talk to Docker: run as root or as a member of the docker group"

if [ -e "$DIR" ] && [ "$FORCE" -eq 0 ]; then
  if [ ! -d "$DIR" ] || [ -n "$(ls -A "$DIR" 2>/dev/null)" ]; then
    die "$DIR already exists; use --force to reinstall (the existing .env is kept)"
  fi
fi

# --------------------------------------------------------------------- input
if [ -z "$API_DOMAIN" ]; then
  if [ "$INTERACTIVE" -eq 1 ]; then
    printf 'Management API domain (for example gateway-api.example.com): '
    read -r API_DOMAIN || true
  else
    die "management API domain is required: bash install.sh --api-domain gateway-api.example.com"
  fi
fi
API_DOMAIN="${API_DOMAIN,,}"
valid_domain "$API_DOMAIN" || die "invalid domain: $API_DOMAIN"

# choose "title" item...: sets CHOICE to the 1-based index; Enter or non-interactive picks 1.
CHOICE=1
choose() {
  local title="$1" i n ans; shift
  CHOICE=1
  [ "$INTERACTIVE" -eq 1 ] || return 0
  printf '%s\n' "$title" >&2
  i=1; for n in "$@"; do printf '  %d) %s\n' "$i" "$n" >&2; i=$((i + 1)); done
  printf 'Choose [1]: ' >&2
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
  warn "Docker network 'remnawave-network' not found; keeping the default, check REMNAWAVE_NETWORK in .env"
fi

SUB_URL=""
if [ "$NETWORK_FOUND" -eq 1 ]; then
  mapfile -t sub_names < <(docker ps --filter "network=$NETWORK" --format '{{.Names}}' 2>/dev/null | grep 'subscription-page' || true)
  if [ "${#sub_names[@]}" -gt 0 ]; then
    if [ "${#sub_names[@]}" -gt 1 ]; then choose "Several subscription-page containers found:" "${sub_names[@]}"; else CHOICE=1; fi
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
NOW="$(date +%s)"
declare -A SEEN=()

add_cand() { # name sans epoch cert key
  local real
  real="$(readlink -f "$4" 2>/dev/null || printf '%s' "$4")"
  [ -z "${SEEN[$real]:-}" ] || return 0
  SEEN[$real]=1
  CANDS+=("$1$SEP$2$SEP$3$SEP$4$SEP$5")
}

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
  [ "$epoch" -gt "$NOW" ] || continue
  for s in $sans; do
    if host_matches "$API_DOMAIN" "$s"; then MATCHES+=("$c"); break; fi
  done
done

CERT_NAME=""; CERT_SANS=""; CERT_EXPIRY=""; CERT_PATH=""; KEY_PATH=""
if [ "${#MATCHES[@]}" -gt 0 ]; then
  mapfile -t MATCHES < <(printf '%s\n' "${MATCHES[@]}" | sort -t "$SEP" -k3,3nr)
  labels=()
  for c in "${MATCHES[@]}"; do
    IFS="$SEP" read -r n sans epoch _c _k <<<"$c"
    labels+=("$n: $sans (expires $(date -u -d "@$epoch" +%Y-%m-%d))")
  done
  if [ "${#MATCHES[@]}" -gt 1 ]; then
    choose "Several certificates cover $API_DOMAIN (latest expiry first):" "${labels[@]}"
  else
    CHOICE=1
  fi
  IFS="$SEP" read -r CERT_NAME CERT_SANS epoch CERT_PATH KEY_PATH <<<"${MATCHES[$((CHOICE - 1))]}"
  CERT_EXPIRY="$(date -u -d "@$epoch" +%Y-%m-%d)"
  safe_path='^/[A-Za-z0-9._/+@-]+$'
  if ! [[ "$CERT_PATH" =~ $safe_path && "$KEY_PATH" =~ $safe_path ]]; then
    warn "certificate paths contain unsupported characters; using placeholders in the Nginx config"
    CERT_NAME=""; CERT_PATH=""; KEY_PATH=""
  fi
fi

cert_summary() {
  if [ -n "$CERT_NAME" ]; then
    printf '%s (%s), expires %s, %s' "$CERT_NAME" "$CERT_SANS" "$CERT_EXPIRY" "$CERT_PATH"
    if [ "$CERT_ISSUED" -eq 1 ]; then printf ' (issued now by certbot)'; fi
  else
    printf 'not found'
  fi
}

# ----------------------------------------------------------------- dry run
if [ "$DRY_RUN" -eq 1 ]; then
  log "DRY RUN: nothing is written or downloaded."
  log "would install into: $DIR (channel: $CHANNEL${VERSION:+, version $VERSION})"
  log "would write: docker-compose.yml, .env (kept if present), nginx/gateway-api.conf"
  log "API domain: $API_DOMAIN"
  log "Remnawave network: $NETWORK (found: $NETWORK_FOUND)"
  log "Subscription Page URL: ${SUB_URL:-not detected, default kept}"
  log "Subscription path prefix: ${SUB_PREFIX:-none}"
  log "Certificate: $(cert_summary)"
  if [ -z "$CERT_PATH" ] && [ "$NO_ISSUE" -eq 0 ]; then log "would offer to issue a Let's Encrypt certificate for $API_DOMAIN"; fi
  exit 0
fi

# ---------------------------------------------------------------- download
TMP="$(mktemp -d)"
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

if [ "$CHANNEL" = release ]; then
  if ! get_release; then
    if [ -n "$EXPLICIT_CHANNEL" ]; then
      die "could not download the release files from $rel_base (does that release exist? use --channel dev for a testing build)"
    fi
    warn "no release found yet; falling back to the dev channel"
    CHANNEL=dev
  else
    for f in docker-compose.yml .env.example; do
      grep -Eq "^[0-9a-f]{64} [ *]${f//./\\.}\$" "$TMP/SHA256SUMS" || die "SHA256SUMS does not list $f"
    done
    (cd "$TMP" && sha256sum --ignore-missing -c SHA256SUMS >/dev/null) || die "checksum verification failed; nothing was installed"
    if grep -q '^GATEWAY_IMAGE=.*:VERSION$' "$TMP/.env.example"; then die "release .env.example is not pinned to a version"; fi
  fi
fi
if [ "$CHANNEL" = dev ]; then
  warn "DEV CHANNEL: development build, for TESTING ONLY. Do not use in production."
  fetch "$raw_base/docker-compose.yml" "$TMP/docker-compose.yml" || die "download failed: $raw_base/docker-compose.yml"
  fetch "$raw_base/.env.example" "$TMP/.env.example" || die "download failed: $raw_base/.env.example"
fi

# ------------------------------------------------- optional certificate issuance
# ask "prompt" default(y|n): returns 0 for yes. Non-interactive: the default.
ask() {
  local ans
  [ "$INTERACTIVE" -eq 1 ] || { [ "$2" = y ]; return; }
  printf '%s' "$1" >&2
  read -r ans || ans=""
  case "${ans,,}" in y|yes|д|да) return 0 ;; n|no|н|нет) return 1 ;; *) [ "$2" = y ] ;; esac
}

local_addrs() { ip -o addr 2>/dev/null | awk '{ sub(/\/.*/, "", $4); print $4 }'; }

issue_cert() {
  local want=0 addrs here a certbot_args email_args=() live dist
  if [ "$ISSUE_CERT" -eq 1 ]; then
    want=1
  elif [ "$INTERACTIVE" -eq 1 ]; then
    ask "Выпустить сертификат Let's Encrypt для $API_DOMAIN? [Y/n] " y && want=1
  fi
  [ "$want" -eq 1 ] || return 0

  if ! command -v certbot >/dev/null 2>&1; then
    # shellcheck source=/dev/null
    dist="$(. /etc/os-release 2>/dev/null && printf '%s' "${ID:-}${ID_LIKE:+ $ID_LIKE}")"
    case " $dist " in
      *" debian "*|*" ubuntu "*) warn "certbot is not installed. Install it yourself: sudo apt install certbot" ;;
      *" fedora "*|*" rhel "*|*" centos "*) warn "certbot is not installed. Install it yourself: sudo dnf install certbot" ;;
      *) warn "certbot is not installed. Install it with your package manager (https://certbot.eff.org/)" ;;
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
    if [ -z "$addrs" ]; then warn "$API_DOMAIN does not resolve yet"; else warn "$API_DOMAIN resolves to ${addrs//$'\n'/ }, which is not an address of this server (behind NAT or a proxy this can be fine)"; fi
    ask "Continue with issuance anyway? [y/N] " n || { warn "certificate issuance skipped"; return 0; }
  fi

  if [ -n "$WEBROOT" ]; then
    [ -d "$WEBROOT" ] || { warn "--webroot $WEBROOT is not a directory; certificate issuance skipped"; return 0; }
    certbot_args=(--webroot -w "$WEBROOT")
  elif ss -ltn 2>/dev/null | awk '$4 ~ /:80$/ { f = 1 } END { exit !f }'; then
    warn "TCP port 80 is busy (probably your Nginx). The script never stops or reconfigures Nginx. Options:"
    warn "  1) rerun with --webroot PATH, where PATH is served by your Nginx for /.well-known/acme-challenge/"
    warn "  2) run certbot yourself (for example a DNS challenge or your Nginx plugin), then rerun this script"
    return 0
  else
    certbot_args=(--standalone)
  fi

  email="$EMAIL"
  if [ -z "$email" ] && [ "$INTERACTIVE" -eq 1 ]; then
    printf "E-mail for Let's Encrypt expiry notices (empty = none): " >&2
    read -r email || email=""
    if [ -n "$email" ] && ! [[ "$email" =~ ^[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}$ ]]; then warn "invalid e-mail; certificate issuance skipped"; return 0; fi
  fi
  if [ -n "$email" ]; then
    email_args=(-m "$email")
  else
    if [ "$INTERACTIVE" -eq 1 ] && ask "Continue without an e-mail (no expiry notices)? [y/N] " n; then
      email_args=(--register-unsafely-without-email)
    else
      warn "certificate issuance skipped: pass --email ADDRESS"
      return 0
    fi
  fi

  certbot_args+=(certonly -d "$API_DOMAIN" --non-interactive --agree-tos "${email_args[@]}")
  if [ "$STAGING" -eq 1 ]; then certbot_args+=(--staging); warn "using the Let's Encrypt STAGING CA: the certificate will not be trusted by clients"; fi
  log "Running: certbot ${certbot_args[*]}"
  if ! certbot "${certbot_args[@]}"; then
    warn "certbot failed; continuing without a certificate (see its output above)"
    return 0
  fi
  live="${GATEWAY_INSTALL_LETSENCRYPT_LIVE:-/etc/letsencrypt/live}/$API_DOMAIN"
  if [ -r "$live/fullchain.pem" ] || [ -e "$live/fullchain.pem" ]; then
    CERT_NAME="$API_DOMAIN"; CERT_SANS="$API_DOMAIN"; CERT_PATH="$live/fullchain.pem"; KEY_PATH="$live/privkey.pem"
    CERT_EXPIRY="$(openssl x509 -in "$CERT_PATH" -noout -enddate 2>/dev/null | sed -n 's/^notAfter=//p' | { read -r d; date -u -d "$d" +%Y-%m-%d 2>/dev/null; } || true)"
    [ -n "$CERT_EXPIRY" ] || CERT_EXPIRY="see: certbot certificates"
    CERT_ISSUED=1
  else
    warn "certbot reported success but $live/fullchain.pem was not found"
  fi
  return 0
}

if [ -z "$CERT_PATH" ] && [ "$NO_ISSUE" -eq 0 ]; then issue_cert; fi

# ------------------------------------------------------------------- install
umask 077
mkdir -p "$DIR/nginx"
chmod 700 "$DIR"
install -m 644 "$TMP/docker-compose.yml" "$DIR/docker-compose.yml"

set_env() { # file key value: value goes through the environment, never through sed/shell
  local f="$1" t
  t="$(mktemp "$f.XXXXXX")"
  K="$2" V="$3" awk 'BEGIN { k = ENVIRON["K"]; v = ENVIRON["V"]; d = 0 }
    !d && index($0, k "=") == 1 { print k "=" v; d = 1; next }
    { print }
    END { if (!d) print k "=" v }' "$f" >"$t"
  mv "$t" "$f"
}

ENV_STATE="created"
if [ -e "$DIR/.env" ]; then
  ENV_STATE="kept (existing .env was not modified)"
  grep -q "^MANAGEMENT_TRUSTED_HOSTS=.*${API_DOMAIN//./\\.}" "$DIR/.env" ||
    warn "existing .env: MANAGEMENT_TRUSTED_HOSTS does not list $API_DOMAIN; check it"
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

(cd "$DIR" && docker compose config -q) || die "docker compose config failed in $DIR; check docker-compose.yml and .env"

# ------------------------------------------------------------------- summary
log ""
log "Installed into $DIR (not started)."
log "  channel:       $CHANNEL"
log "  .env:          $ENV_STATE"
log "  API domain:    $API_DOMAIN"
if [ "$NETWORK_FOUND" -eq 1 ]; then log "  network:       $NETWORK"; else log "  network:       $NETWORK (not found, default kept)"; fi
log "  subscription:  ${SUB_URL:-not detected, default kept}${SUB_PREFIX:+  prefix: $SUB_PREFIX}"
log "  certificate:   $(cert_summary)"
log ""
log "Next steps:"
n=1
if [ -z "$CERT_PATH" ]; then
  log " $n. Get a certificate for $API_DOMAIN (not issued by this script), then fix the CHANGE_ME paths in $DIR/nginx/gateway-api.conf:"
  log "      sudo certbot certonly --standalone -d $API_DOMAIN"
  log "    (wildcard instead: sudo certbot certonly --manual --preferred-challenges dns -d '*.${API_DOMAIN#*.}')"
  n=$((n + 1))
fi
log " $n. Configure Nginx yourself (this script never touches it). Reference server block with the certificate paths:"
log "      $DIR/nginx/gateway-api.conf   (steps: docs/install/docker-compose.md, section \"Switch the Remnawave Nginx\")"
n=$((n + 1))
log " $n. Start the gateway and check it:"
log "      cd $DIR && docker compose up -d && curl -fsS http://127.0.0.1:3021/readyz"
log ""
log "Then create an API token: cd $DIR && docker compose exec gateway gateway token:create"
