# Agent guide

Remnawave subscription gateway: Rust, official Laravel for Rust framework (crate `laravel-rust`), binary `gateway`.

## Layout

- `src/` library crate `app` (config, policy, proxy, render, settings, storage, auth) and binary `gateway`
- `database/migrations/` PostgreSQL migrations
- `tests/` integration tests and fixtures
- `docs/` the only documentation source (MkDocs, bilingual); `mkdocs.yml` defines navigation
- `scripts/docs-to-wiki.py` generates the GitHub Wiki from `docs/`
- `deploy/` Compose, `.env.example`, Nginx examples
- `.github/` workflows and templates

## Verify before finishing

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Integration tests use `GATEWAY_TEST_DATABASE_URL` and `GATEWAY_TEST_REDIS_URL`.

## Rules

- Never push to or merge into `main`; work on feature branches targeting `dev`.
- No production access, real domains, IPs or credentials anywhere; use `example.com` and `203.0.113.0/24`.
- Framework first: prefer Laravel for Rust facilities and conventions before adding a dependency; record deviations as an ADR in `docs/adr/`.
- Docs: one canonical page per topic, link instead of repeating. Russian is the canonical default language (`docs/X.md`); English is a second language (`docs/X.en.md`). Every docs change must update `docs/X.en.md` in the same commit. The GitHub Wiki is generated from `docs/` by `.github/workflows/wiki.yml`; never edit it by hand.
- Tests first for business behavior; do not claim compatibility or benchmarks that were not actually run.
