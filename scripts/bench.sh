#!/usr/bin/env bash
# Benchmark: k6 against a fixed 2 KiB nginx mock upstream, direct baseline versus the gateway for
# allowed-warm, allowed-cold, blocked and outage (PostgreSQL stopped, fail-open), at several VU levels.
# Writes bench/results/<date>.md (+ raw k6 summaries in bench/results/<date>/).
#
#   docker build -t rsg:e2e . && scripts/bench.sh
#
# REPORT_ONLY=1 regenerates the report from the saved bench/results/<date>/ files without running.
# Env: LEVELS="10 50 200"  DURATION=30s  SCENARIOS="direct warm cold blocked outage"
#      K6_IMAGE=grafana/k6  GATEWAY_IMAGE=rsg:e2e  (+ gateway env passthrough: GW_ENV="-e DATABASE_MAX_CONNECTIONS=20")
# Everything shares one network namespace (see tests/e2e/lib.sh), and k6, the mock upstream, the gateway,
# PostgreSQL and Valkey all compete for the same CPUs: numbers are for comparing scenarios on one
# machine, not capacity claims.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
E2E_PREFIX=rsg-bench
MOCK_KIND=nginx
WORK="$(mktemp -d)"
MOCK_NGINX_CONF="$ROOT/bench/mock/nginx.conf"
MOCK_SRV_FILE="$WORK/sub"
# shellcheck source=../tests/e2e/lib.sh
source "$ROOT/tests/e2e/lib.sh"

LEVELS="${LEVELS:-10 50 200}"
DURATION="${DURATION:-30s}"
SCENARIOS="${SCENARIOS:-direct warm cold blocked outage}"
K6_IMAGE="${K6_IMAGE:-grafana/k6}"
GW_ENV="${GW_ENV:-}"
DATE="$(date +%F)"
OUT="$ROOT/bench/results/$DATE"
REPORT="$ROOT/bench/results/$DATE.md"
mkdir -p "$OUT"
trap 'stack_cleanup; rm -rf "$WORK"' EXIT
[[ -n "${REPORT_ONLY:-}" ]] || stack_cleanup

BOOT="$(openssl rand -hex 32)"
TOKEN="$BOOT"
if [[ -z "${REPORT_ONLY:-}" ]]; then
echo "== starting stack"
stack_base_up || { echo "stack failed"; exit 2; }
# shellcheck disable=SC2086
gw_start -e FAIL_OPEN_ENABLED=true -e "MANAGEMENT_API_TOKEN=$BOOT" $GW_ENV
wait_until 90 gw_ready || { echo "gateway not ready"; docker logs "$GWC" | tail; exit 2; }

echo "== blocking 100 devices for the blocked scenario"
items="$(jq -nc '[range(0;100) | {shortId:"benchshort1", hwid:("bench-blkd-" + (. | tostring | ("0000"+.)[-4:]) + "-device")}]')"
mgmt POST /devices/block/bulk "{\"items\":$items}"
[[ "$R_CODE" == 200 ]] || { echo "bulk block failed: $R_CODE"; exit 2; }

metric() { dx curl -sS http://127.0.0.1:3021/metrics | awk -v m="$1" '$1==m {print $2}'; }
snap() { for m in gateway_decisions_allow_total gateway_decisions_block_total gateway_decisions_unknown_total gateway_fail_open_total \
  gateway_db_lookups_total gateway_db_errors_total gateway_lookup_deadline_exceeded_total gateway_l1_hits_total gateway_l2_hits_total; do
  echo "$m $(metric "$m")"; done; }

run_one() { # run_one <scenario> <vus>
  local sc="$1" vus="$2" name="$1-$2" target
  target=http://127.0.0.1:3020
  [[ "$sc" == direct ]] && target=http://127.0.0.1:3010
  echo "-- $name ($DURATION)"
  snap >"$OUT/$name.before"
  : >"$OUT/$name.stats"
  touch "$OUT/$name.run"
  (
    while [[ -e "$OUT/$name.run" ]]; do
      docker stats --no-stream --format '{{.CPUPerc}}|{{.MemUsage}}' "$GWC" >>"$OUT/$name.stats" 2>/dev/null
    done
  ) &
  local sampler=$!
  docker run --rm --name "${E2E_PREFIX}-k6" --network "container:$ANCHOR" --user "$(id -u):$(id -g)" \
    -v "$ROOT/bench:/bench:ro" -v "$OUT:/out" \
    -e "SCENARIO=$sc" -e "TARGET=$target" -e "VUS=$vus" -e "DURATION=$DURATION" -e "RUN_ID=$name-$RANDOM" \
    -e "OUT=/out/$name.json" "$K6_IMAGE" run --quiet /bench/k6.js >"$OUT/$name.k6.log" 2>&1
  rm -f "$OUT/$name.run"
  wait "$sampler" 2>/dev/null
  snap >"$OUT/$name.after"
  [[ -s "$OUT/$name.json" ]] || { echo "   k6 produced no summary:"; tail -5 "$OUT/$name.k6.log"; }
  sleep 3
}

for sc in $SCENARIOS; do
  [[ "$sc" == outage ]] && { pg_kill; sleep 2; }
  for v in $LEVELS; do run_one "$sc" "$v"; done
  [[ "$sc" == outage ]] && { pg_start; }
done

fi

echo "== writing $REPORT"
{
  echo "# Benchmark results $DATE"
  echo
  echo "Dev machine (WSL2), single run per cell, not a capacity claim. k6, the mock upstream, the gateway, PostgreSQL and Valkey share one machine and one network namespace."
  echo
  echo "## Environment"
  echo
  echo '```'
  echo "date:    $(date -u +%FT%TZ)"
  echo "kernel:  $(uname -r)"
  echo "docker:  $(docker version --format '{{.Server.Version}}')"
  lscpu | grep -E 'Model name|^CPU\(s\)|Thread|Core|MHz|L2|L3'
  free -h | head -2
  echo "images:  gateway=$GATEWAY_IMAGE ($(docker image inspect "$GATEWAY_IMAGE" --format '{{.Id}}' | cut -c1-19))"
  echo "         postgres=$PG_IMAGE valkey=$VALKEY_IMAGE nginx(mock)=$NGINX_IMAGE"
  echo "         k6=$(docker run --rm "$K6_IMAGE" version | head -1)"
  echo "gateway env: defaults (L1 TTL 5s, DATABASE_MAX_CONNECTIONS 5, LOOKUP_DEADLINE_MS 300, FAIL_OPEN_ENABLED=true) ${GW_ENV:+plus $GW_ENV}"
  echo "load:    constant VUs, $DURATION per cell, one 2048-byte upstream body, keep-alive on"
  echo '```'
  echo
  echo "## Results"
  echo
  echo "CPU is the gateway container's \`docker stats\` CPU% (100% = one core), sampled every 1-2 s (mean / max). RSS is the maximum sampled. Err% is the k6 \`http_req_failed\` rate (non-2xx/3xx or connection error)."
  echo
  echo "| Scenario | VUs | RPS | p50 ms | p95 ms | p99 ms | Err % | Gateway CPU mean/max % | Gateway RSS max MiB |"
  echo "|---|---|---|---|---|---|---|---|---|"
  for sc in $SCENARIOS; do
    for v in $LEVELS; do
      n="$sc-$v"
      [[ -s "$OUT/$n.json" ]] || { echo "| $sc | $v | no data | | | | | | |"; continue; }
      cpu="$(awk -F'|' '{gsub("%","",$1); $1+=0; s+=$1; n++; if($1>m)m=$1} END{ if(n) printf "%.0f / %.0f", s/n, m; else print "n/a"}' "$OUT/$n.stats")"
      rss="$(awk -F'|' '{split($2,a," "); v=a[1]; if(v ~ /GiB/){sub("GiB","",v); v*=1024} else {sub("MiB","",v)} v+=0; if(v>m)m=v} END{ if(m) printf "%.0f", m; else print "n/a"}' "$OUT/$n.stats")"
      [[ "$sc" == direct ]] && { cpu="n/a (no gateway)"; rss="n/a"; }
      jq -r --arg sc "$sc" --arg cpu "$cpu" --arg rss "$rss" \
        '"| \($sc) | \(.vus) | \(.rps|floor) | \(.latencyMs.p50*100|round/100) | \(.latencyMs.p95*100|round/100) | \(.latencyMs.p99*100|round/100) | \(.failedRate*10000|round/100) | \($cpu) | \($rss) |"' "$OUT/$n.json"
    done
  done
  echo
  echo "## Gateway decision counters per run (delta over the run)"
  echo
  echo "Shows what each scenario actually exercised: unknown decisions mean the lookup deadline or an open circuit was hit and the fail-open policy applied."
  echo
  echo "| Run | allow | block | unknown | fail-open | db lookups | db errors | deadline exceeded | L1 hits | L2 hits |"
  echo "|---|---|---|---|---|---|---|---|---|---|"
  for sc in $SCENARIOS; do
    [[ "$sc" == direct ]] && continue
    for v in $LEVELS; do
      n="$sc-$v"
      [[ -s "$OUT/$n.before" && -s "$OUT/$n.after" ]] || continue
      d() { awk -v m="$1" 'NR==FNR{b[$1]=$2;next} $1==m{printf "%d", $2-b[m]}' "$OUT/$n.before" "$OUT/$n.after"; }
      echo "| $n | $(d gateway_decisions_allow_total) | $(d gateway_decisions_block_total) | $(d gateway_decisions_unknown_total) | $(d gateway_fail_open_total) | $(d gateway_db_lookups_total) | $(d gateway_db_errors_total) | $(d gateway_lookup_deadline_exceeded_total) | $(d gateway_l1_hits_total) | $(d gateway_l2_hits_total) |"
    done
  done
} >"$REPORT"
cat "$REPORT"
