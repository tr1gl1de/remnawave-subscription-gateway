# Contributing

## Development setup

Requirements: the Rust toolchain pinned in `rust-toolchain.toml` (installed automatically by `rustup`), Docker for PostgreSQL and Valkey.

```bash
docker run -d --name gw-pg -e POSTGRES_USER=gateway_test -e POSTGRES_PASSWORD=gateway_test \
  -e POSTGRES_DB=gateway_test -p 5432:5432 postgres:18.6
docker run -d --name gw-valkey -p 6379:6379 valkey/valkey:9.1.2-alpine

export GATEWAY_TEST_DATABASE_URL=postgres://gateway_test:gateway_test@127.0.0.1:5432/gateway_test
export GATEWAY_TEST_REDIS_URL=redis://127.0.0.1:6379
# the storage tests expect a migrated database
DATABASE_URL=$GATEWAY_TEST_DATABASE_URL cargo run --locked --bin gateway -- migrate --force --no-interaction

cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Documentation: `pip install -r docs/requirements.txt && mkdocs serve`.

## Test-driven development

Business behavior (policy, cache consistency, auth lifecycle, renderers, DTO validation, HTTP contracts) follows red, green, refactor: write the failing test, confirm it fails for the expected reason, implement the minimum, then refactor. Scaffolding and exploratory spikes are exempt, but add regression tests for what they uncover. Use a deterministic clock, injected storage and upstream fakes, real PostgreSQL and Valkey for integration tests, and no sleeps (use barriers or controlled time). Tests must be isolated and parallel-safe. The full matrix is in [docs/contribute/testing.md](docs/contribute/testing.md).

## Branches

- Work on feature branches and open pull requests into `dev`.
- `main` and stable releases (`v*.*.*` tags, `latest` image) are owner-only. Do not open pull requests against `main`.
- Dev images (`dev`, `sha-<short>`) are published from `dev` automatically.

## Pull requests

Keep changes focused, follow the PR template, and keep docs to one canonical page per topic. Docs are bilingual: Russian is the default (`docs/X.md`) and English is `docs/X.en.md`; update both in the same commit. The GitHub Wiki is generated from `docs/` and must never be edited by hand. Never commit real domains, IP addresses, tokens or production configuration; use `example.com` and `203.0.113.0/24`. Report vulnerabilities privately, see [SECURITY.md](SECURITY.md).
