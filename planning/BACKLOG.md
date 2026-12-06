# Backlog (task DAG)

Status: TODO · RUNNING · DONE · BLOCKED. Owner = subagent model tier or coordinator. Evidence = commit + commands run.

| ID | Task | Deps | Owner | Status | Evidence / notes |
|---|---|---|---|---|---|
| G00 | Framework spike/scaffold | — | coordinator | DONE | laravel-rust 0.2.0 compiles; two listeners in one process verified (raw Axum 3020 + `Application::serve` 3021); `gateway list` shows framework commands; `gateway migrate --force` ran 2 migrations on PostgreSQL 18.6 |
| G01 | Contracts/test harness, framework-first deps | G00 | opus | DONE | traits `BlockSource`/`DecisionCache`, `Clock`/`ManualClock`, config errors; dependency audit ADR-0002 |
| G02 | PG migrations/repositories + integration tests | G01 | opus | DONE | tests/storage.rs 7/7 on PostgreSQL 18.6 + Valkey (netns workaround) |
| G03 | Proxy transport/router | G01 | opus | DONE | mock-upstream tests: no redirects, no decompression, streaming, timeouts, Host preserved, hop-by-hop stripped |
| G04 | Client research & fixtures | G00 | haiku | DONE | research DONE (coordinator); golden fixtures validated by mihomo 1.19.34, xray 26.11.9, sing-box 1.14.6 |
| G05 | Cache/fail policy | G01 | coordinator | DONE | 14 policy tests: L1/L2/PG, expiry, outage, breaker, epoch, AOF stale, race, deadline, bounded L1 |
| G06 | Response renderers | G01,G04 | coordinator | DONE | Base64/raw/Xray/Mihomo/sing-box, golden fixtures, header safety |
| G07 | Token lifecycle (service + CLI) | G01,G02 | opus | DONE | management_auth 4/4 + console_token 1/1 on real PG (x3 runs); tokens rsgw_ + 32 random bytes hex |
| G08 | Block CRUD/bulk + audit (management API) | G02,G05 | opus | DONE | management_api 15/15 on real PG (x3 runs) |
| G09 | Settings/overrides/preview | G02,G06 | opus | DONE | If-Match → 409; preview non-persistent; DELETE with JSON body |
| G10 | Deployment/TLS examples | G00 | sonnet | DONE | validate-deploy.sh: compose config + nginx -t both modes pass; image build NOT run yet; healthcheck depends on /healthz (G12) |
| G11 | CI/docs site scaffolding | G00 | sonnet | DONE | actionlint clean; mkdocs build OK (non-strict until all pages exist); workflows not yet run on GitHub; cargo deny not yet run |
| G12 | Integrate listeners/hot path | G03,G05,G06,G07,G08,G09 | opus | DONE | subscription_hot_path 17, startup_init 6, startup_ops 5; real-binary E2E: auto-migrate, block/allow, fail-closed 503, PG-down recovery, SIGTERM |
| G13 | OpenAPI/export/TS | G12 | sonnet | DONE | offline `openapi:export`; Redocly lint clean; openapi_contract 10 + openapi_errors 3; CI openapi job green |
| G14 | E2E outage and benchmark | G10,G12 | sonnet | DONE | scripts/e2e.sh 89/89 (docker run in shared netns; compose not exercised); k6 results in bench/results/2026-12-06.md; image 187 MB |
| G15 | Final docs/release validation | G11,G13,G14 | opus | DONE | Outage bug root-caused (TTL-bounded enforcement, not epoch/L1 loss) and fixed: known blocks stay enforced from L1 while storage cannot answer; 6 new policy tests (3 red first). CLIENT_FORMAT_RULES wired (config + hot path tests). Latency histograms gateway_policy_lookup_seconds / gateway_upstream_seconds. fmt, clippy -D warnings, cargo test green; 167 tests also green on real PostgreSQL 18.6 + Valkey 9.1.2; scripts/e2e.sh 94/94 on rsg:g15; validate-deploy.sh ok; mkdocs --strict + lychee --offline 0 errors; cargo deny check ok (0.22.3); release checklist in docs/operate/release-checklist.md |

## Known blockers
- CI on GitHub: all 8 CI jobs green on dev; dev image published to GHCR (`dev`, `sha-*`, amd64+arm64 on native runners, ~5 min). release.yml uses the same pattern but has never run.
- Dev host: Docker published ports and container↔container bridge traffic hang. Workaround: shared network namespace (`docker run --network container:<pg>`).
- Owner decisions: no license (all rights reserved, 2026-12-06); management API semantics confirmed (409 on stale If-Match, re-block replaces override, token-protected /api/v1/health, rate limiting in Nginx); known blocks stay enforced from L1 for the whole storage outage, beyond cache TTLs (confirmed 2026-12-06). Pending: stable release, production deploy.
