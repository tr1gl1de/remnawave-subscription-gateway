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
| Failure | storage outage at startup, migration recovery, both stores down, circuit breaker, stale AOF recovery |
| Concurrency | read/write and block/unblock races |
| Settings | global/override inheritance, nulls, restart |
| Rendering | response format, no real hosts, unknown user agent, conditional `304` and refresh restoration |
| Proxy | path, query and header correctness, redirects, SSRF, hop-by-hop headers, secret redaction |
| Auth | bootstrap, reset, rotate, grace, previous-token limits, concurrent rotation, CLI sync, no resurrection, unauthorized routes, management storage errors |
| Delivery | Nginx fallback and fail-closed, OpenAPI offline generation and contract, Compose syntax, integration smoke |

## Benchmarks

k6 against a mock upstream: direct baseline versus gateway for allowed warm, allowed cold, blocked and outage, at several concurrency levels, reporting CPU, RSS, p50/p95/p99 and error rate on fixed hardware and versions. Numbers are published only when measured; there is no throughput guarantee.

## Commands

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
