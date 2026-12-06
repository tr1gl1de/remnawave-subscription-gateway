#!/usr/bin/env bash
# Shared helpers for scripts/e2e.sh and scripts/bench.sh.
#
# Topology: Docker bridge networking hangs on the reference dev machine (WSL2), so one "anchor"
# container owns a network namespace and every other container joins it with
# `--network container:<anchor>`. All services talk over 127.0.0.1 on distinct ports:
#   postgres 5432, valkey 6379, mock upstream 3010, gateway 3020/3021, nginx 8443.
# The anchor is a separate idle container so postgres/valkey/gateway can be stopped freely.
# shellcheck shell=bash

: "${E2E_PREFIX:=rsg-e2e}"
: "${GATEWAY_IMAGE:=rsg:e2e}"
: "${PG_IMAGE:=postgres:18.6}"
: "${VALKEY_IMAGE:=valkey/valkey:9.1.2-alpine}"
: "${NGINX_IMAGE:=nginx:1.30}"
: "${MOCK_IMAGE:=python:3.13-slim}"
LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ANCHOR="${E2E_PREFIX}-anchor"
PGC="${E2E_PREFIX}-pg"
VKC="${E2E_PREFIX}-valkey"
MOCKC="${E2E_PREFIX}-mock"
GWC="${E2E_PREFIX}-gw"
NGXC="${E2E_PREFIX}-nginx"
CLIENTC="${E2E_PREFIX}-client"
PG_PASSWORD="e2e-$(openssl rand -hex 8)"

stack_cleanup() {
  local c
  for c in "$NGXC" "$GWC" "$CLIENTC" "$MOCKC" "$VKC" "$PGC" "$ANCHOR" "${E2E_PREFIX}-k6" "${E2E_PREFIX}-tmp"; do
    docker rm -fv "$c" >/dev/null 2>&1 || true
  done
}

# Run a command in the shared namespace, via the client container (the gateway image ships curl).
dx() { docker exec "$CLIENTC" "$@"; }

wait_until() { # wait_until <seconds> <cmd...>
  local deadline=$((SECONDS + $1))
  shift
  while ((SECONDS < deadline)); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 0.5
  done
  return 1
}

stack_certs() { # stack_certs <dir>: self-signed wildcard cert laid out like letsencrypt
  mkdir -p "$1/live/example.com"
  openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=example.com" \
    -addext "subjectAltName=DNS:example.com,DNS:*.example.com" \
    -keyout "$1/live/example.com/privkey.pem" -out "$1/live/example.com/fullchain.pem" 2>/dev/null
  chmod -R a+rX "$1"
}

stack_base_up() { # anchor + postgres + valkey + mock upstream + client
  docker run -d --name "$ANCHOR" --entrypoint sleep "$MOCK_IMAGE" infinity >/dev/null
  docker run -d --name "$PGC" --network "container:$ANCHOR" \
    -e POSTGRES_USER=gateway -e POSTGRES_DB=gateway -e POSTGRES_PASSWORD="$PG_PASSWORD" -e TZ=UTC \
    "$PG_IMAGE" >/dev/null
  docker run -d --name "$VKC" --network "container:$ANCHOR" "$VALKEY_IMAGE" \
    valkey-server --appendonly yes --appendfsync everysec --maxmemory 64mb --maxmemory-policy allkeys-lru >/dev/null
  if [[ "${MOCK_KIND:-python}" == nginx ]]; then
    # Benchmarks: static 2 KiB body served by nginx (see bench/mock/nginx.conf); no request recording.
    head -c 2048 /dev/zero | tr '\0' 'x' >"$MOCK_SRV_FILE"
    chmod a+r "$MOCK_SRV_FILE"
    docker run -d --name "$MOCKC" --network "container:$ANCHOR" \
      -v "$MOCK_NGINX_CONF:/etc/nginx/nginx.conf:ro" -v "$MOCK_SRV_FILE:/srv/sub:ro" "$NGINX_IMAGE" >/dev/null
  else
    docker run -d --name "$MOCKC" --network "container:$ANCHOR" \
      -v "$LIB_DIR/mock_upstream.py:/m.py:ro" "$MOCK_IMAGE" python -u /m.py 3010 >/dev/null
  fi
  docker run -d --name "$CLIENTC" --network "container:$ANCHOR" --entrypoint sleep "$GATEWAY_IMAGE" infinity >/dev/null
  # The postgres entrypoint runs a temporary server during init; require a stable real query.
  wait_until 90 docker exec -e PGPASSWORD="$PG_PASSWORD" "$PGC" psql -h 127.0.0.1 -U gateway -d gateway -tAc 'select 1' || return 1
  sleep 2
  wait_until 90 docker exec -e PGPASSWORD="$PG_PASSWORD" "$PGC" psql -h 127.0.0.1 -U gateway -d gateway -tAc 'select 1' || return 1
  wait_until 30 docker exec "$VKC" valkey-cli ping || return 1
  if [[ "${MOCK_KIND:-python}" == nginx ]]; then
    wait_until 30 dx curl -fsS -o /dev/null http://127.0.0.1:3010/x || return 1
  else
    wait_until 30 dx curl -fsS http://127.0.0.1:3010/__mock/stats || return 1
  fi
}

pg_start() { docker start "$PGC" >/dev/null; }
pg_kill() { docker kill "$PGC" >/dev/null; }
vk_start() { docker start "$VKC" >/dev/null; }
vk_kill() { docker kill "$VKC" >/dev/null; }
psql_q() { docker exec -e PGPASSWORD="$PG_PASSWORD" "$PGC" psql -h 127.0.0.1 -U gateway -d "${PGDB:-gateway}" -tAc "$1"; }

# gw_start <extra docker args...>; database is $GW_DB (default "gateway").
gw_start() {
  docker rm -fv "$GWC" >/dev/null 2>&1 || true
  docker run -d --name "$GWC" --network "container:$ANCHOR" \
    -e "DATABASE_URL=postgresql://gateway:${PG_PASSWORD}@127.0.0.1:5432/${GW_DB:-gateway}" \
    -e REDIS_URL=redis://127.0.0.1:6379/0 \
    -e REMNAWAVE_SUBSCRIPTION_URL=http://127.0.0.1:3010 \
    -e MANAGEMENT_TRUSTED_HOSTS=gateway-api.example.com \
    -e LOG_LEVEL=info \
    "$@" "$GATEWAY_IMAGE" >/dev/null
  wait_until 60 dx curl -fsS -o /dev/null http://127.0.0.1:3021/healthz
}
gw_stop() { docker stop -t 10 "$GWC" >/dev/null; }
gw_ready() { # management + schema ready
  [[ "$(dx curl -sS http://127.0.0.1:3021/readyz 2>/dev/null | jq -r '.managementReady' 2>/dev/null)" == true ]]
}

nginx_start() { # nginx_start <fail-open|fail-closed> <repo root> <workdir with certs/>
  local mode="$1" root="$2" work="$3"
  docker rm -fv "$NGXC" >/dev/null 2>&1 || true
  # Only adaptation: listen on 8443 (shared namespace; the upstream ports already match the topology).
  sed 's/listen 443 ssl/listen 8443 ssl/g' "$root/deploy/nginx/$mode.conf" >"$work/$mode.conf"
  docker run -d --name "$NGXC" --network "container:$ANCHOR" \
    -v "$work/$mode.conf:/etc/nginx/conf.d/default.conf:ro" \
    -v "$work/certs/live/example.com:/etc/letsencrypt/live/example.com:ro" \
    "$NGINX_IMAGE" >/dev/null
  wait_until 30 dx curl -sk --http1.1 --resolve sub.example.com:8443:127.0.0.1 -o /dev/null https://sub.example.com:8443/probe
}

# Results of the request helpers: R_CODE, R_HDR (lowercased header block), R_BODY.
_parse() {
  local all="$1"
  R_CODE="$(printf '%s' "${all%%$'\n'*}" | awk '{print $2}')"
  R_HDR="$(printf '%s' "${all%%$'\r\n\r\n'*}" | tr 'A-Z' 'a-z')"
  R_BODY="${all#*$'\r\n\r\n'}"
}
# sub <path> [hwid|-] [curl args...]: direct to the gateway subscription listener.
sub() {
  local path="$1" hwid="${2:--}"
  shift 2 || shift $#
  local args=(-sS --max-time 15 -i -A 'Happ/1.0')
  [[ "$hwid" != "-" ]] && args+=(-H "x-hwid: $hwid")
  _parse "$(dx curl "${args[@]}" "$@" "http://127.0.0.1:3020$path" 2>&1)"
}
# ngx <host> <path> [hwid|-] [curl args...]: through nginx on 8443.
ngx() {
  local host="$1" path="$2" hwid="${3:--}"
  shift 3 || shift $#
  local args=(-sSk --http1.1 --max-time 20 -i -A 'Happ/1.0' --resolve "$host:8443:127.0.0.1")
  [[ "$hwid" != "-" ]] && args+=(-H "x-hwid: $hwid")
  _parse "$(dx curl "${args[@]}" "$@" "https://$host:8443$path" 2>&1)"
}
# mgmt <METHOD> <path> [json]: management API directly on 3021 with $TOKEN.
mgmt() {
  local m="$1" p="$2" j="${3:-}"
  local args=(-sS --max-time 15 -i -X "$m" -H "Authorization: Bearer ${TOKEN:-}")
  [[ -n "$j" ]] && args+=(-H 'Content-Type: application/json' -d "$j")
  _parse "$(dx curl "${args[@]}" "http://127.0.0.1:3021/api/v1$p" 2>&1)"
}
mock_count() { dx curl -sS http://127.0.0.1:3010/__mock/stats | jq -r .count; }
mock_inm_seen() { dx curl -sS http://127.0.0.1:3010/__mock/stats | jq -r '[.log[] | select(.inm != null)] | length'; }
