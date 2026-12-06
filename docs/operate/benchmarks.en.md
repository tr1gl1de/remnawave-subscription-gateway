# Benchmarks

Measured numbers from one run on a development machine. They compare scenarios with each other on that machine. They are **not** capacity figures, sizing advice or a throughput guarantee, and they say nothing about a production host, a real network or real clients.

The run used the image built before the G15 changes (latency histograms, outage enforcement of known blocks); it was not repeated afterwards.

Method, scripts and the full raw report: `scripts/bench.sh`, `bench/k6.js`, `bench/results/2026-12-06.md` (see [Testing](../contribute/testing.md#benchmarks)).

## Setup

| | |
|---|---|
| Machine | WSL2 on Windows, Intel Core i5-12400F (6 cores, 12 threads), 23 GiB RAM, kernel 6.18.33.2-microsoft-standard-WSL2 |
| Docker | 29.8.1 |
| Gateway | the release image built from this repository (`rsg:e2e`), default configuration, `FAIL_OPEN_ENABLED=true` |
| Storage | PostgreSQL 18.6, Valkey 9.1.2 |
| Upstream | nginx 1.30 serving a fixed 2048-byte body |
| Load | k6 v2.4.0, constant VUs, 30 s per cell, keep-alive, one run per cell |

All containers, including k6, share one network namespace and one machine, so k6, the upstream, PostgreSQL, Valkey and the gateway compete for the same CPUs. Loopback traffic stands in for the network. Every run is a single sample: no repetition, no confidence intervals.

Scenarios:

- **direct**: k6 straight to the mock upstream (baseline).
- **warm**: gateway, allowed devices from a pool of 100 HWIDs, so almost every decision is an L1 hit.
- **cold**: gateway, a unique HWID per request, so every decision is a PostgreSQL lookup (allow results are cached but never reused here).
- **blocked**: gateway, 100 pre-blocked devices; the placeholder is rendered locally and the upstream is not called.
- **outage**: PostgreSQL stopped, fail-open: every decision is unknown and the request is proxied.

## Results

Latency in ms. CPU is the gateway container's `docker stats` value (100% is one core), mean / max of 1-2 s samples. RSS is the maximum sampled.

| Scenario | VUs | RPS | p50 | p95 | p99 | Errors | Gateway CPU % | Gateway RSS MiB |
|---|---|---|---|---|---|---|---|---|
| direct | 10 | 56786 | 0.11 | 0.23 | 0.35 | 0 | - | - |
| direct | 50 | 112065 | 0.25 | 1.05 | 2.19 | 0 | - | - |
| direct | 200 | 102828 | 0.85 | 4.08 | 7.73 | 0 | - | - |
| warm | 10 | 26475 | 0.30 | 0.46 | 0.61 | 0 | 218 / 238 | 15 |
| warm | 50 | 56598 | 0.74 | 1.61 | 2.48 | 0 | 277 / 334 | 27 |
| warm | 200 | 53623 | 2.90 | 7.44 | 12.23 | 0 | 315 / 383 | 44 |
| cold | 10 | 13961 | 0.62 | 0.91 | 1.20 | 0 | 275 / 322 | 60 |
| cold | 50 | 19938 | 2.34 | 3.29 | 4.20 | 0 | 315 / 376 | 76 |
| cold | 200 | 19621 | 9.75 | 12.69 | 14.40 | 0 | 304 / 384 | 87 |
| blocked | 10 | 47080 | 0.14 | 0.28 | 0.40 | 0 | 144 / 169 | 81 |
| blocked | 50 | 99636 | 0.35 | 1.07 | 1.88 | 0 | 137 / 166 | 81 |
| blocked | 200 | 95269 | 1.28 | 4.53 | 7.94 | 0 | 137 / 167 | 79 |
| outage | 10 | 19738 | 0.42 | 0.61 | 0.78 | 0 | 215 / 254 | 77 |
| outage | 50 | 45990 | 0.95 | 1.75 | 2.60 | 0 | 299 / 353 | 74 |
| outage | 200 | 48938 | 3.41 | 7.51 | 12.46 | 0 | 347 / 414 | 79 |

"Errors" is the k6 failed-request rate (connection errors and non-2xx/3xx responses). Per-run gateway counters in the raw report confirm what each scenario exercised: warm was almost entirely L1 hits, cold did one PostgreSQL lookup per request with no lookup errors or deadline overruns, and outage produced only unknown decisions, all proxied by fail-open.

## Reading the numbers

- The load generator and the gateway share the CPU, and the gateway container used several cores at the higher loads. The lower gateway rows at 50 and 200 VUs (compared with direct) partly reflect that contention rather than a limit of the gateway alone.
- Throughput at 200 VUs is not higher than at 50 VUs in any scenario: the machine was saturated, not the gateway proven to scale.
- Cold lookups are limited by PostgreSQL and the default pool of 5 connections, in a setup where PostgreSQL runs on the same machine. No tuning was tried.
- Real devices, TLS termination in Nginx, and a real Remnawave subscription page were not part of this measurement.

To reproduce on your own hardware: `docker build -t rsg:e2e . && scripts/bench.sh`, then compare against your own numbers only.
