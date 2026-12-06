// k6 load script for scripts/bench.sh. One scenario per run, selected by env:
//   SCENARIO  direct | warm | cold | blocked | outage
//   TARGET    base URL (gateway 3020 or mock upstream 3010), no trailing slash
//   VUS, DURATION, OUT (summary JSON path), RUN_ID
// Synthetic identifiers only.
import http from 'k6/http';
import { check } from 'k6';

const SCENARIO = __ENV.SCENARIO || 'direct';
const TARGET = __ENV.TARGET || 'http://127.0.0.1:3020';
const RUN_ID = __ENV.RUN_ID || 'r0';
const POOL = 100; // HWID pool size for warm and blocked
const PATH = '/benchshort1';

export const options = {
  scenarios: {
    load: {
      executor: 'constant-vus',
      vus: parseInt(__ENV.VUS || '10', 10),
      duration: __ENV.DURATION || '30s',
    },
  },
  summaryTrendStats: ['avg', 'min', 'med', 'p(90)', 'p(95)', 'p(99)', 'max'],
  // Keep the console quiet; the JSON summary is the artifact.
  noConnectionReuse: false,
};

function hwid(prefix, i) {
  return `bench-${prefix}-${String(i).padStart(4, '0')}-device`;
}

export default function () {
  let id;
  switch (SCENARIO) {
    case 'warm':
      id = hwid('pool', (__VU + __ITER) % POOL);
      break;
    case 'blocked':
      id = hwid('blkd', (__VU + __ITER) % POOL); // blocked in advance by scripts/bench.sh
      break;
    case 'cold':
    case 'outage':
    default:
      id = `bench-${RUN_ID}-${__VU}-${__ITER}`;
  }
  const res = http.get(`${TARGET}${PATH}`, {
    headers: { 'x-hwid': id, 'user-agent': 'Happ/1.0' },
    tags: { name: SCENARIO },
  });
  if (SCENARIO === 'blocked') {
    check(res, {
      'status 200': (r) => r.status === 200,
      'placeholder served': (r) => r.headers['X-Device-Blocked'] === 'true',
    });
  } else {
    check(res, {
      'status 200': (r) => r.status === 200,
      'upstream body (2048 bytes)': (r) => r.body && r.body.length === 2048,
    });
  }
}

export function handleSummary(data) {
  const d = data.metrics.http_req_duration.values;
  const out = {
    scenario: SCENARIO,
    vus: parseInt(__ENV.VUS || '10', 10),
    duration: __ENV.DURATION || '30s',
    requests: data.metrics.http_reqs.values.count,
    rps: data.metrics.http_reqs.values.rate,
    failedRate: data.metrics.http_req_failed.values.rate,
    checksPassRate: data.metrics.checks ? data.metrics.checks.values.rate : null,
    latencyMs: { avg: d.avg, p50: d.med, p90: d['p(90)'], p95: d['p(95)'], p99: d['p(99)'], max: d.max },
  };
  return { [__ENV.OUT || '/out/summary.json']: JSON.stringify(out, null, 2) };
}
