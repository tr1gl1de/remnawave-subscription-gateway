#!/usr/bin/env bash
# End-to-end suite: real PostgreSQL + Valkey, mock Remnawave upstream, the gateway image and nginx
# with the deploy/nginx configs. Fully automated; prints a PASS/FAIL table and exits non-zero on failure.
#
#   docker build -t rsg:e2e .   # once
#   scripts/e2e.sh
#
# Containers share one network namespace (see tests/e2e/lib.sh) because bridge networking hangs on the
# reference dev machine, so deploy/docker-compose.yml itself is NOT exercised here: the same images and
# environment are started with `docker run` instead. Synthetic data only; no tokens are printed.
# Env: GATEWAY_IMAGE (default rsg:e2e), KEEP=1 to leave containers for debugging.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../tests/e2e/lib.sh
source "$ROOT/tests/e2e/lib.sh"

WORK="$(mktemp -d)"
RESULTS=()
FAILS=0
cleanup() {
  [[ -n "${KEEP:-}" ]] || stack_cleanup
  rm -rf "$WORK"
}
trap cleanup EXIT
stack_cleanup

ok() { # ok <name> <condition exit status> [detail]
  local name="$1" rc="$2" detail="${3:-}"
  if [[ "$rc" == 0 ]]; then
    RESULTS+=("PASS|$name|")
    echo "  PASS  $name"
  else
    RESULTS+=("FAIL|$name|$detail")
    FAILS=$((FAILS + 1))
    echo "  FAIL  $name  $detail"
  fi
}
eq() { # eq <name> <actual> <expected>
  if [[ "$2" == "$3" ]]; then ok "$1" 0; else ok "$1" 1 "got '$2' want '$3'"; fi
}
has() { # has <name> <haystack> <needle>
  if [[ "$2" == *"$3"* ]]; then ok "$1" 0; else ok "$1" 1 "missing '$3'"; fi
}
lacks() { # lacks <name> <haystack> <needle>
  if [[ "$2" != *"$3"* ]]; then ok "$1" 0; else ok "$1" 1 "unexpected '$3'"; fi
}
hw() { echo "e2e-$1-$RANDOM$RANDOM"; }
MARK="MOCK-SUBSCRIPTION-BODY"
SID=e2eshort1
metric() { dx curl -sS http://127.0.0.1:3021/metrics | awk -v m="$1" '$1==m {print $2}'; }
block() { # block <hwid> [expiresAt]
  local j
  j="$(jq -nc --arg s "$SID" --arg h "$1" --arg e "${2:-}" '{shortId:$s,hwid:$h,reason:"e2e"} + (if $e=="" then {} else {expiresAt:$e} end)')"
  mgmt POST /devices/block "$j"
}
is_placeholder() { # after sub: code 200, marker header, no upstream body
  [[ "$R_CODE" == 200 && "$R_HDR" == *"x-device-blocked: true"* && "$R_BODY" != *"$MARK"* ]]
}
is_real() { [[ "$R_CODE" == 200 && "$R_BODY" == *"$MARK"* && "$R_HDR" != *"x-device-blocked"* ]]; }
chk() { local n="$1" d="${2:-}"; shift 2; if "$@"; then ok "$n" 0; else ok "$n" 1 "$d code=$R_CODE"; fi; }

echo "== preparing stack (anchor, postgres $PG_IMAGE, valkey, mock upstream)"
stack_certs "$WORK/certs"
stack_base_up || { echo "stack failed to start"; docker logs "$PGC" 2>&1 | tail -5; exit 2; }

############################################################################
echo "== 1. first start on an empty database: auto-migrations, token:create"
GW_DB=gateway_cli
docker exec -e PGPASSWORD="$PG_PASSWORD" "$PGC" psql -h 127.0.0.1 -U gateway -d gateway -qc 'create database gateway_cli' >/dev/null
PGDB=gateway_cli
eq "db empty before first start" "$(psql_q "select count(*) from information_schema.tables where table_schema='public'")" 0
gw_start -e FAIL_OPEN_ENABLED=true
wait_until 90 gw_ready
ok "auto-migrations: readyz managementReady after first start" $?
tables="$(psql_q "select count(*) from information_schema.tables where table_schema='public'")"
chk "auto-migrations: schema created ($tables tables)" "" test "$tables" -gt 0
has "migration logged without secrets" "$(docker logs "$GWC" 2>&1)" "migrat"
lacks "no password in logs" "$(docker logs "$GWC" 2>&1)" "$PG_PASSWORD"
TOKEN=bogus mgmt GET /auth/token
eq "management disabled (401) before any token" "$R_CODE" 401
out="$(docker exec "$GWC" gateway token:create --json 2>/dev/null)"
CLI_TOKEN="$(printf '%s' "$out" | jq -r '.token // empty' 2>/dev/null)"
eq "token:create prints a 69 char rsgw_ token" "${#CLI_TOKEN}:${CLI_TOKEN:0:5}" "69:rsgw_"
TOKEN="$CLI_TOKEN" mgmt GET /auth/token
eq "CLI token authorizes management API" "$R_CODE" 200
docker exec "$GWC" gateway token:create --json >/dev/null 2>&1
eq "second token:create fails (exit 1)" "$?" 1
st="$(docker exec "$GWC" gateway token:status --json 2>/dev/null)"
eq "token:status reports no previous token" "$(printf '%s' "$st" | jq -r '.hasPrevious')" false
gw_stop

echo "== 2. bootstrap via MANAGEMENT_API_TOKEN on a second fresh database"
GW_DB=gateway
BOOT="$(openssl rand -hex 32)"
TOKEN="$BOOT"
PGDB=gateway
gw_start -e FAIL_OPEN_ENABLED=true -e L1_CACHE_TTL_SECONDS=30 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready
ok "readyz managementReady (fresh DB, auto-migrate)" $?
mgmt GET /auth/token
eq "bootstrap token authorizes (200)" "$R_CODE" 200
eq "bootstrap token is the current slot" "$(printf '%s' "$R_BODY" | jq -r .callerSlot)" current
lacks "bootstrap token never logged" "$(docker logs "$GWC" 2>&1)" "$BOOT"
TOKEN=wrong mgmt GET /auth/token
eq "wrong token rejected (401)" "$R_CODE" 401
TOKEN="$BOOT"

echo "== 3. health, readiness, metrics"
eq "/healthz 200 ok" "$(dx curl -sS http://127.0.0.1:3021/healthz)" ok
ready="$(dx curl -sS http://127.0.0.1:3021/readyz)"
eq "/readyz ready=true" "$(printf '%s' "$ready" | jq -r .ready)" true
eq "/readyz schemaReady/settingsLoaded/epochAuthoritative" \
  "$(printf '%s' "$ready" | jq -r '[.schemaReady,.settingsLoaded,.epochAuthoritative]|join(",")')" true,true,true
eq "/readyz dbCircuit,cacheCircuit closed" "$(printf '%s' "$ready" | jq -r '[.dbCircuit,.cacheCircuit]|join(",")')" closed,closed
has "/metrics Prometheus text" "$(dx curl -sS http://127.0.0.1:3021/metrics)" "gateway_requests_subscription_total"
lacks "subscription listener does not serve /metrics (proxied)" "$(dx curl -sS -A Happ/1.0 http://127.0.0.1:3020/metrics)" gateway_requests
eq "management Host not trusted -> 400" "$(dx curl -sS -o /dev/null -w '%{http_code}' -H 'Host: evil.example.org' http://127.0.0.1:3021/healthz)" 400

echo "== 4. hot path: passthrough, block (3 formats), unblock refresh, expiry"
H1="$(hw one)"
dx curl -sS http://127.0.0.1:3010/__mock/reset >/dev/null
sub "/$SID" "$H1"
chk "unknown device, allowed -> real body" "" is_real
has "upstream ETag forwarded on allowed" "$R_HDR" 'etag: "mock-v1"'
block "$H1"
eq "block created (201)" "$R_CODE" 201
c0="$(mock_count)"
sub "/$SID" "$H1"
chk "blocked (Base64) -> placeholder 200, no upstream body" "" is_placeholder
sub "/$SID/json" "$H1"
chk "blocked (/json) -> placeholder" "" is_placeholder
chk "blocked /json body is valid JSON" "" bash -c 'printf %s "$1" | jq -e . >/dev/null' _ "$R_BODY"
sub "/$SID/mihomo" "$H1"
chk "blocked (/mihomo) -> placeholder" "" is_placeholder
sub "/$SID" "$H1" --head
eq "HEAD on blocked -> 200" "$R_CODE" 200
eq "upstream not called for blocked requests" "$(mock_count)" "$c0"
sub "/$SID" -
chk "no x-hwid header -> passthrough even for blocked shortId" "" is_real
sub "/$SID" "$(hw other)"
chk "other HWID, same shortId -> allowed" "" is_real
mgmt POST /devices/check "$(jq -nc --arg s "$SID" --arg h "$H1" '{shortId:$s,hwid:$h}')"
eq "devices/check blocked=true" "$(printf '%s' "$R_BODY" | jq -r .blocked)" true
# unblock then refresh with the validator the client would have cached
mgmt POST /devices/unblock "$(jq -nc --arg s "$SID" --arg h "$H1" '{shortId:$s,hwid:$h}')"
eq "unblock 200 removed=true" "$R_CODE:$(printf '%s' "$R_BODY" | jq -r .removed)" 200:true
dx curl -sS http://127.0.0.1:3010/__mock/reset >/dev/null
sub "/$SID" "$H1" -H 'If-None-Match: "mock-v1"' -H 'If-Modified-Since: Wed, 01 Jan 2025 00:00:00 GMT'
chk "after unblock, refresh with If-None-Match -> 200 real body (no 304)" "" is_real
eq "gateway stripped If-None-Match toward upstream" "$(mock_inm_seen)" 0
# direct to the mock, validators do produce 304: proves the stripping matters
eq "mock itself answers 304 to If-None-Match (control)" \
  "$(dx curl -sS -o /dev/null -w '%{http_code}' -H 'If-None-Match: "mock-v1"' http://127.0.0.1:3010/x)" 304
# expiry
H2="$(hw exp)"
exp="$(date -u -d '+5 seconds' +%Y-%m-%dT%H:%M:%SZ)"
block "$H2" "$exp"
sub "/$SID" "$H2"
chk "block with expiresAt (+5s) enforced" "" is_placeholder
sleep 6 # controlled wait: block expires; L1 TTL is capped to the expiry
sub "/$SID" "$H2"
chk "after expiresAt the device is allowed again" "" is_real
mgmt POST /devices/check "$(jq -nc --arg s "$SID" --arg h "$H2" '{shortId:$s,hwid:$h}')"
eq "expired block reports blocked=false" "$(printf '%s' "$R_BODY" | jq -r .blocked)" false

echo "== 4b. locked subscription: allowlist, enrollment window, attempts"
LSID=e2elocked1
HK="$(hw approved)"; HU="$(hw stranger)"
policy() { # policy <revision> <enrollmentUntil or "">
  mgmt PUT /subscriptions/access-policy "$(jq -nc --arg s "$LSID" --arg h "$HK" --arg e "$2" --argjson r "$1" \
    '{shortId:$s,locked:true,allowedHwids:[$h],revision:$r,enrollmentUntil:(if $e=="" then null else $e end)}')"
}
attempts() { mgmt GET "/subscriptions/access-attempts?shortId=$LSID"; }
sub "/$LSID" "$HU"
chk "no policy: any device allowed" "" is_real
policy 1 ""
eq "PUT access-policy 200" "$R_CODE" 200
c0="$(mock_count)"
sub "/$LSID" "$HU" -H 'x-device-os: Android'
chk "locked: unknown device -> placeholder" "" is_placeholder
sub "/$LSID" -
chk "locked: no HWID -> placeholder" "" is_placeholder
sub "/$LSID" - -A 'Mozilla/5.0'
chk "locked: browser -> page, no upstream body" "" is_placeholder
has "browser page is HTML" "$R_HDR" "content-type: text/html"
eq "locked: upstream not called" "$(mock_count)" "$c0"
sub "/$LSID" "$HK"
chk "locked: approved device allowed" "" is_real
attempts_seen() { attempts; [[ "$(printf '%s' "$R_BODY" | jq -r '.items | map(.hwid + "/" + .platform) | join(",")')" == "$HU/Android" ]]; }
wait_until 10 attempts_seen
ok "only the device with an HWID is journaled" $?
policy 0 ""
eq "stale revision -> 409" "$R_CODE" 409
policy 2 "$(date -u -d '+5 seconds' +%Y-%m-%dT%H:%M:%SZ)"
sub "/$LSID" "$HU"
chk "enrollment window open: unknown device allowed" "" is_real
sleep 6 # controlled wait: the window ends without any API call
sub "/$LSID" "$HU"
chk "enrollment window over: placeholder again" "" is_placeholder
mgmt DELETE /subscriptions/access-policy "$(jq -nc --arg s "$LSID" '{shortId:$s}')"
eq "DELETE access-policy removed=true" "$R_CODE:$(printf '%s' "$R_BODY" | jq -r .removed)" 200:true
sub "/$LSID" "$HU"
chk "policy removed: any device allowed" "" is_real
attempts
eq "attempts removed with the policy" "$(printf '%s' "$R_BODY" | jq -r '.items | length')" 0
policy 1 "" # stays locked for the outage and restart phases

echo "== 5. storage outages, fail-open"
HB="$(hw known)" # blocked and warmed in L1 before the outage
block "$HB" >/dev/null
HV="$(hw valkeydown)"; block "$HV" >/dev/null   # blocked, never looked up: not in any cache
HP="$(hw pgrecover)"; block "$HP" >/dev/null    # blocked, never looked up: used after recovery
vk_kill
sub "/$SID" "$HV"
chk "Valkey stopped: decision still comes from PostgreSQL (placeholder)" "" is_placeholder
sub "/$SID" "$(hw fresh)"
chk "Valkey stopped: allowed device still proxied" "" is_real
vk_start; wait_until 30 docker exec "$VKC" valkey-cli ping
sub "/$SID" "$HB" # warm L1 after the Valkey restart
chk "known block warmed in L1" "" is_placeholder
pg_kill
f0="$(metric gateway_fail_open_total)"
sub "/$SID" "$(hw pgdown)"
chk "PG stopped, fail-open: unknown decision proxied to upstream" "" is_real
chk "fail-open counter increased" "" test "$(metric gateway_fail_open_total)" != "$f0"
sub "/$SID" "$HB"
chk "PG stopped: known block (L1) still enforced" "" is_placeholder
sub "/$SID" -
chk "PG stopped: request without HWID passes through" "" is_real
sub "/$LSID" "$HU"
chk "PG stopped: lock still enforced" "" is_placeholder
sub "/$LSID" -
chk "PG stopped: lock still enforced without HWID" "" is_placeholder
mgmt GET /devices/blocked
eq "PG stopped: management API fails closed (503)" "$R_CODE" 503
eq "PG stopped: /healthz stays 200" "$(dx curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:3021/healthz)" 200
eq "PG stopped: /readyz stays 200 (proxy still ready)" "$(dx curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:3021/readyz)" 200
vk_kill
sub "/$SID" "$(hw both)"
chk "PG and Valkey stopped, fail-open: proxied" "" is_real
sub "/$SID" "$HB"
chk "both stopped: known block (L1) still enforced" "" is_placeholder
vk_start; pg_start
ok_recover=1
for _ in $(seq 1 90); do
  sub "/$SID" "$HP"
  if is_placeholder; then ok_recover=0; break; fi
  sleep 1
done
ok "PG restarted: block enforced again without restarting the gateway" "$ok_recover" "still $R_CODE after 90s"
wait_until 30 gw_ready
mgmt GET /devices/blocked
eq "PG restarted: management API recovers (200)" "$R_CODE" 200

echo "== 5b. known block outlives cache TTLs and a Valkey restart during a PostgreSQL outage"
gw_start -e FAIL_OPEN_ENABLED=true -e L1_CACHE_TTL_SECONDS=1 -e L2_CACHE_TTL_SECONDS=2 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready
HS="$(hw stale)"; block "$HS" >/dev/null
HN="$(hw neverseen)"; block "$HN" >/dev/null   # blocked, never looked up: unknown during the outage
sub "/$SID" "$HS"
chk "stale phase: block confirmed from PostgreSQL" "" is_placeholder
pg_kill
vk_kill; vk_start; wait_until 30 docker exec "$VKC" valkey-cli ping
docker exec "$VKC" valkey-cli FLUSHALL >/dev/null # Valkey came back without its data
s0="$(metric gateway_l1_stale_blocks_total)"
sleep 3 # controlled wait: past both the L1 (1 s) and L2 (2 s) TTLs
sub "/$SID" "$HS"
chk "PG down, Valkey restarted empty, TTLs passed: known block still enforced" "" is_placeholder
chk "stale-block counter increased" "" test "$(metric gateway_l1_stale_blocks_total)" != "$s0"
sub "/$SID" "$HN"
chk "PG down: a block never looked up is unknown -> fail-open proxied" "" is_real
has "/metrics exports the lookup latency histogram" "$(dx curl -sS http://127.0.0.1:3021/metrics)" 'gateway_policy_lookup_seconds_bucket{le="+Inf"}'
pg_start
wait_until 90 gw_ready

sub "/$LSID" "$HU"
chk "lock enforced after gateway restarts" "" is_placeholder

echo "== 6. storage outages, fail-closed"
gw_start -e FAIL_OPEN_ENABLED=false -e L1_CACHE_TTL_SECONDS=30 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready
sub "/$SID" "$(hw warm)"
chk "fail-closed, healthy storage: allowed device proxied" "" is_real
pg_kill
f0="$(metric gateway_fail_closed_total)"
sub "/$SID" "$(hw closed)"
eq "PG stopped, fail-closed: 503" "$R_CODE" 503
has "503 has Cache-Control: no-store" "$R_HDR" "cache-control: no-store"
has "503 has Retry-After" "$R_HDR" "retry-after:"
lacks "503 does not leak upstream body" "$R_BODY" "$MARK"
chk "fail-closed counter increased" "" test "$(metric gateway_fail_closed_total)" != "$f0"
sub "/$SID" -
chk "fail-closed: request without HWID still passes" "" is_real
vk_kill
sub "/$SID" "$(hw closed2)"
eq "PG and Valkey stopped, fail-closed: 503" "$R_CODE" 503
vk_start; pg_start
ok_recover=1
for _ in $(seq 1 90); do
  sub "/$SID" "$(hw recover)"
  if is_real; then ok_recover=0; break; fi
  sleep 1
done
ok "fail-closed gateway recovers after PG restart (no gateway restart)" "$ok_recover" "still $R_CODE"
# back to the fail-open gateway for the nginx phase
gw_start -e FAIL_OPEN_ENABLED=true -e L1_CACHE_TTL_SECONDS=30 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready

echo "== 7. nginx fail-open (deploy/nginx/fail-open.conf)"
nginx_start fail-open "$ROOT" "$WORK"
HN="$(hw ngx)"; HNB="$(hw ngxblocked)"
block "$HNB" >/dev/null
ngx sub.example.com "/$SID" "$HN"
chk "Host sub.example.com via nginx -> real body" "" is_real
ngx sub-alt.example.com "/$SID" "$HNB"
chk "Host sub-alt.example.com, blocked device -> placeholder" "" is_placeholder
ngx gateway-api.example.com /api/v1/auth/token - -H "Authorization: Bearer $BOOT"
eq "management API through nginx with MANAGEMENT_TRUSTED_HOSTS (200)" "$R_CODE" 200
ngx gateway-api.example.com /api/v1/auth/token -
eq "management API through nginx without token (401)" "$R_CODE" 401
ngx gateway-api.example.com /healthz -
eq "/healthz not exposed on the management domain (404)" "$R_CODE" 404
ngx gateway-api.example.com /metrics -
eq "/metrics not exposed on the management domain (404)" "$R_CODE" 404
c0="$(mock_count)"
gw_stop
ngx sub.example.com "/$SID" "$HNB"
chk "gateway stopped, fail-open nginx: falls back to upstream backup (real body)" "" is_real
ngx sub.example.com "/$SID" "$HNB"
chk "second request during outage also served by backup" "" is_real
chk "backup upstream was actually called" "" test "$(mock_count)" -gt "$c0"
echo "   note: this fallback is the documented fail-open trade-off: the blocked device got the real body"

echo "== 8. nginx fail-closed (deploy/nginx/fail-closed.conf)"
gw_start -e FAIL_OPEN_ENABLED=true -e L1_CACHE_TTL_SECONDS=30 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready
nginx_start fail-closed "$ROOT" "$WORK"
ngx sub.example.com "/$SID" "$HNB"
chk "fail-closed nginx, gateway up: blocked -> placeholder" "" is_placeholder
c0="$(mock_count)"
gw_stop
ngx sub.example.com "/$SID" "$HNB"
is_502() { [[ "$R_CODE" == 502 && "$R_BODY" != *"$MARK"* ]]; }
chk "gateway stopped, fail-closed nginx: 502, no upstream body" "" is_502
eq "backup upstream not called under fail-closed" "$(mock_count)" "$c0"

echo "== 9. token rotation with grace period"
gw_start -e FAIL_OPEN_ENABLED=true -e L1_CACHE_TTL_SECONDS=30 -e "MANAGEMENT_API_TOKEN=$BOOT"
wait_until 90 gw_ready
TOKEN="$BOOT" mgmt POST /auth/token/rotate '{"gracePeriodSeconds":3600}'
eq "rotate (current token) -> 200" "$R_CODE" 200
NEW="$(printf '%s' "$R_BODY" | jq -r .token)"
eq "new token has rsgw_ prefix, 69 chars" "${NEW:0:5}:${#NEW}" "rsgw_:69"
eq "rotate response is no-store" "$(printf '%s' "$R_HDR" | grep -c 'cache-control: no-store')" 1
TOKEN="$BOOT" mgmt GET /auth/token
eq "old token still works during grace (slot previous)" "$R_CODE:$(printf '%s' "$R_BODY" | jq -r .callerSlot)" 200:previous
TOKEN="$BOOT" mgmt GET /devices/blocked
eq "old token can do normal ops" "$R_CODE" 200
TOKEN="$BOOT" mgmt POST /auth/token/rotate '{}'
eq "old token cannot rotate (403)" "$R_CODE:$(printf '%s' "$R_BODY" | jq -r .error.code)" 403:current_token_required
TOKEN="$BOOT" mgmt POST /auth/token/revoke-previous
eq "old token cannot revoke-previous (403)" "$R_CODE" 403
TOKEN="$NEW" mgmt GET /auth/token
eq "new token works (slot current)" "$R_CODE:$(printf '%s' "$R_BODY" | jq -r .callerSlot)" 200:current
ngx gateway-api.example.com /api/v1/auth/token - -H "Authorization: Bearer $BOOT"
eq "old token works through nginx during grace" "$R_CODE" 200
TOKEN="$NEW" mgmt POST /auth/token/revoke-previous
eq "revoke-previous by current token -> 200" "$R_CODE" 200
TOKEN="$BOOT" mgmt GET /auth/token
eq "old token revoked (401)" "$R_CODE" 401
st="$(docker exec "$GWC" gateway token:status --json 2>/dev/null)"
eq "token:status: version 3 (create, rotate, revoke-previous), no previous" "$(printf '%s' "$st" | jq -r '[.version,.hasPrevious]|join(",")')" 3,false
lacks "tokens never logged" "$(docker logs "$GWC" 2>&1)" "$NEW"

echo
echo "== RESULTS"
printf '%-6s %s\n' STATUS SCENARIO
for r in "${RESULTS[@]}"; do
  IFS='|' read -r s n d <<<"$r"
  printf '%-6s %s%s\n' "$s" "$n" "${d:+   [$d]}"
done
echo
echo "total=${#RESULTS[@]} failed=$FAILS"
if ((FAILS > 0)); then
  echo "--- gateway logs (tail, sanitized)"
  docker logs "$GWC" 2>&1 | tail -25 | sed -E "s/rsgw_[0-9a-f]+/rsgw_<redacted>/g; s/$PG_PASSWORD/<pw>/g"
  exit 1
fi
