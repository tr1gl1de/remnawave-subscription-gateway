# Testing

Business behavior is developed test-first (red, green, refactor). Exploratory spikes and scaffolding are exempt but get regression tests afterwards. No coverage percentage is targeted; critical branches are.

## Rules

- Deterministic clock, injected storage and upstream interfaces, failure fakes.
- Real PostgreSQL and Valkey (CI services or local containers via `GATEWAY_TEST_DATABASE_URL` and `GATEWAY_TEST_REDIS_URL`), a mock Remnawave server, never production connections.
- No sleeps: use barriers and controlled time. Tests are independent and parallel-safe (isolated schemas and ports).
- Tests with real devices or clients are manual and are reported as not tested until executed.

## Matrix

| Area | Cases |
|---|---|
| Config | default `true`/`false`, malformed ENV, port and URL validation |
| HWID | missing, invalid, malformed policy |
| Decisions | allow, block, expiry across L1, L2, PostgreSQL; negative cache; TTL and bounds |
| Locked subscriptions | decision order, no or malformed HWID, browser, window end with the decision in L1 and L2, stale revision, attempt journal bounds, outage, restart in an outage |
| Failure | storage outage at startup, migration recovery, both stores down, circuit breaker, stale AOF recovery, known blocks enforced through an outage and a Valkey restart |
| Concurrency | read/write and block/unblock races |
| Settings | global/override inheritance, nulls, restart |
| Rendering | response format, no real hosts, unknown user agent, conditional `304` and refresh restoration |
| Proxy | path, query and header correctness, redirects, SSRF, hop-by-hop headers, secret redaction |
| Auth | bootstrap, reset, rotate, grace, previous-token limits, concurrent rotation, CLI sync, no resurrection, unauthorized routes, management storage errors |
| Delivery | Nginx fallback and fail-closed, OpenAPI offline generation and contract, Compose syntax, integration smoke |

## End-to-end suite

`scripts/e2e.sh` starts real PostgreSQL 18.6 and Valkey 9.1.2, a mock Remnawave upstream (`tests/e2e/mock_upstream.py`, deterministic body, `ETag`, `If-None-Match` handling, request recording), the gateway image and nginx 1.30 with the `deploy/nginx` configs (only the listen port changed, self-signed certificates, `curl --resolve` for `Host` routing). It prints a PASS/FAIL table and exits non-zero on any failure. Build the image first: `docker build -t rsg:e2e .`.

It covers first-start migrations, both token bootstrap paths, passthrough, blocking in all three formats, locked subscriptions, unblock refresh without `304`, expiry, PostgreSQL and Valkey outages with fail-open and fail-closed, recovery without a restart, Nginx fallback and fail-closed behavior, the management API through Nginx, token rotation with grace, and `/healthz`, `/readyz`, `/metrics`. Expiry and the end of an enrollment window use one controlled 6 s wait each and the outage enforcement of known blocks one 3 s wait (past short L1 and L2 TTLs, after a Valkey restart without data); recovery is polled with a deadline.

Docker bridge networking hangs on the reference dev machine (WSL2), so every container joins one anchor container's network namespace (`--network container:<anchor>`) and talks over `127.0.0.1`. For that reason `deploy/docker-compose.yml` itself is **not** exercised end to end; the same images and environment run through `docker run`. Compose is only syntax-checked by `scripts/validate-deploy.sh`.

## Benchmarks

`scripts/bench.sh` runs k6 (`bench/k6.js`, `grafana/k6` image) against an nginx mock upstream with a fixed 2 KiB body: direct baseline versus gateway for allowed warm, allowed cold, blocked and outage at 10, 50 and 200 VUs, reporting CPU and RSS (`docker stats`), p50/p95/p99, RPS and error rate, with hardware and versions recorded in `bench/results/<date>.md`. Published numbers and caveats: [Benchmarks](../operate/benchmarks.md). There is no throughput guarantee.

## Commands

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
