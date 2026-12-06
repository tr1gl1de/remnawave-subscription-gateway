# ADR 0002: Framework-first dependencies

- Status: accepted (task G01)
- Date: 2026-12-06
- Framework: `laravel-rust` =0.2.0. The bundled docs and sources of that version are the reference.
  The online docs (laravel.com/rust/docs, "0.x Main") were checked for the same topics.

## Context

The owner wants the gateway to use Laravel for Rust facilities instead of third-party crates
wherever the framework offers the same semantics, to reduce dependencies. The hot-path guarantees
in `spec/ARCHITECTURE.md` must hold:

- hard per-operation timeouts (Valkey 100 ms, PostgreSQL 200 ms including pool acquisition, a
  total lookup deadline) and circuit breakers;
- lazy connections, so startup never blocks or fails on PostgreSQL or Valkey;
- a proxy that doesn't follow redirects or decompress, streams bodies, strips hop-by-hop headers,
  keeps the original `Host`, and has connect and total timeouts.

The subscription listener (port 3020) runs on a raw Axum router, **outside** any Laravel request.
The management API (port 3021) is a normal Laravel application.

## Decision

Direct dependencies went from 28 to 15. Where a type must match the framework's (Axum, reqwest,
regex, UUID, time), the framework's re-export is used. A separate direct dependency is not.

| Crate | Decision | Framework facility, or why it stays |
|---|---|---|
| `laravel-rust` | KEEP | The framework. It now enables `database-postgres` and `redis`. |
| `laravel-openapi` | KEEP | Framework package, reserved for the OpenAPI work in G13. |
| `axum` | REPLACE | `laravel::axum`: the same crate and version the framework serves with. |
| `http` | REPLACE | `laravel::axum::http`. |
| `bytes` | REPLACE | `laravel::axum::body::Bytes`. |
| `futures-util` | REPLACE | `laravel::stream::{StreamExt, TryStreamExt, stream!}`. |
| `redis` | REPLACE | `laravel::redis`: `RedisManager`, `Connection`, and `client::AsyncCommands` (see below). |
| `reqwest` | REPLACE (re-export) | `laravel::http::client::reqwest`. The framework `Client` is **not** used for proxying (see below). |
| `url` | REPLACE | `laravel::http::client::reqwest::Url`, which is `url::Url` re-exported. |
| `time` | REPLACE | `laravel::time::{Timestamp, SignedDuration}` (Jiff). Serde writes RFC 3339 and reads any RFC 3339 offset. |
| `uuid` | REPLACE | `laravel::str::Uuid` (re-export of `uuid::Uuid`), and `laravel::str::uuid()` for new IDs. |
| `getrandom` | REPLACE | `laravel::crypt::Encrypter::generate_key(Cipher::Aes256Gcm)`: exactly 32 bytes from the OS CSPRNG (G07, see below). |
| `hex` | REMOVE | Replaced by a three-line std formatter, `domain::to_hex`, also used for token hex. |
| `regex` | REPLACE | `laravel::validation::regex`, a documented re-export of the regex crate. |
| `dotenvy` | REMOVE | It was unused. The framework loads `.env` itself. |
| `tokio` | KEEP | Runtime, timers, `net` and the test macros. The framework doesn't re-export Tokio. |
| `moka` | KEEP | The framework `memory` cache store is unbounded (no capacity or eviction). It sits behind one mutex, stores values as serialized strings, and uses wall-clock expiry. L1 needs a bounded cache (100k entries), per-entry freshness and lock-free reads. |
| `async-trait` | KEEP | `BlockSource` and `DecisionCache` are used as `Arc<dyn Trait>`. Native async trait methods aren't dyn-compatible. No framework equivalent. |
| `arc-swap` | KEEP | Atomic config snapshots, as the architecture asks. No framework equivalent. |
| `base64` | KEEP | Placeholder bodies and `base64:` headers. The framework has no public Base64 API (its own Base64 use is internal). |
| `percent-encoding` | KEEP | URI fragment labels. No public framework encoder: `laravel::url` only generates routes. |
| `sha2` | KEEP | The spec requires SHA-256 token digests and cache-key digests. `laravel::hash` only covers password hashing (bcrypt/argon). |
| `subtle` | KEEP | The spec requires constant-time token comparison. No public framework equivalent. |
| `serde`, `serde_json` | KEEP | Derive macros resolve `::serde`. The framework docs use both crates directly. |
| `serde_norway` | KEEP | Mihomo YAML. The framework has no YAML support. |
| `thiserror` | KEEP | Typed error enums that callers match on. `laravel::Error` is opaque. |
| `tracing` | KEEP | Logging macros. The framework's docs use `tracing::` directly, and there is no re-export. |

The raw `sqlx` calls in `storage/pg.rs` (previously through `laravel::db::sqlx`) now go through
the framework query layer: `db::query!` on an `AnyConnection` or `AnyTransaction`, with
`AnyRow::try_get`.

### PostgreSQL (`storage/pg.rs`)

- Queries use `db::query!(conn_or_tx, "... {value} ...")`, which binds every captured value. They
  bind `Timestamp`, `Uuid`, `serde_json::Value` (JSONB) and `&[u8]` (BYTEA) natively.
- `Timestamp` binds as `timestamptz` and reads back from the `timestamp` columns. SQLx runs every
  connection in UTC, so the values are UTC, as before. The values are truncated to microseconds,
  the column precision.
- `Pg::new(AnyConnection)` takes the application's connection (`app.resolve::<DatabaseManager>()`).
- `Pg::connect_lazy(url, max, acquire_timeout)` builds a dedicated pool with
  `DatabaseManager::new(..).default_connection()`. Both are lazy: the pool opens on the first query.
- Transactions are `AnyTransaction<'static>`, from `conn.begin()`, and are committed or rolled back
  explicitly.
- The pool's `acquire_timeout` is `DATABASE_TIMEOUT_MS`, and `max_connections` is
  `DATABASE_MAX_CONNECTIONS`. Both are applied in `src/config/database.rs`, a framework
  `#[config::section]` file. That gives **one** pool for the hot path, management and migrations,
  per "PG 200 ms inclusive acquisition, pool 5".
- `gateway migrate --force` ran fine against PostgreSQL 18.6 with the 200 ms acquire timeout.
- The hard per-lookup bound is still the policy engine's `tokio::time::timeout(DATABASE_TIMEOUT_MS)`
  around `find_active`, which includes acquisition. The pool timeout is a backstop.
- The framework has no per-query timeout. The framework variable `DB_MAX_CONNECTIONS` is overridden
  by the gateway's `DATABASE_MAX_CONNECTIONS`.

### Valkey (`storage/valkey.rs`)

- The adapter runs on a framework `laravel::redis::Connection`: either
  `Valkey::from_connection(app_manager.default_connection()?)`, or a dedicated
  `Valkey::new(url, timeout)` that builds a standalone `RedisManager`.
- Building never connects. `valkey://` is normalized to `redis://`.
- The response timeout is `VALKEY_TIMEOUT_MS`, and the connect timeout is ten times that, as before.
  `src/config/redis.rs` (a `#[config::section]` file) applies the same settings to the framework's
  `default` and `cache` connections when `REDIS_URL` is set.
- The framework adds two behaviours:
  - a `PING` before a command after more than 5 s idle;
  - one retry of reads after a dropped connection.

  Both stay inside the policy engine's 100 ms per-operation timeout and circuit breaker.
- Connecting retries up to three times with a backoff of up to 1 s. The hot path doesn't wait for
  that, because it is cut at 100 ms.

### Upstream proxy (`proxy/mod.rs`)

The framework `laravel::http::client::Client` was evaluated and rejected for transparent proxying:

1. Sending requires an application context (`Context::expect_for`). It panics on the raw 3020
   listener unless every request is wrapped in `app.scope(..)`.
2. It inserts `User-Agent: Laravel-Rust/0.2.0` when the client sent none. Remnawave picks the
   response format from the User-Agent.
3. `PendingRequest::header` *replaces* repeated headers and accepts only UTF-8 values.
4. Its `info` tracing span records `url.full`, and its debug log records the path. The path holds
   the subscription short ID, which the spec forbids logging.
5. Streaming applies the timeout per chunk, not as a total.

The proxy therefore keeps reqwest, through the framework's own re-export
(`laravel::http::client::reqwest`), with these settings:

- `redirect::Policy::none()`, `referer(false)`;
- `no_gzip`/`no_brotli`/`no_deflate`/`no_zstd`, so the guarantee holds even if feature unification
  ever enables decompression;
- connect and total timeouts, streamed bodies, `no_proxy`.

The framework's reqwest is built with `rustls-no-provider`. Building the Laravel application
installs rustls's `ring` provider (`try_create` does it first). So `Upstream::new` must run after
the application is created, which `main` does. Tests create a throwaway application once to
install the provider. That fixes the previously failing `target_cannot_escape_the_upstream` test.

New tests run against a loopback mock upstream. They cover:

- method, path, query and body forwarding, with the `Host` header preserved;
- hop-by-hop and conditional headers stripped;
- no `User-Agent` invented;
- redirects returned, not followed;
- encoded bodies not decompressed;
- streaming before the upstream finishes;
- the total timeout.

### Framework services outside a request

- `Application::scope(f)` boots the application once, then runs `f` in a `Context`. That costs one
  `Arc` allocation plus a task-local per call, and it panics if boot fails.
- The hot path doesn't need it. `RedisManager` and `DatabaseManager` can be resolved once with
  `app.resolve::<T>()` (no scope needed) or built standalone. Their connections work without a
  context, since `Context::current()` is optional in the db and redis layers.
- `laravel::now()` *does* need a context. The hot path's `SystemClock` therefore uses
  `Timestamp::now()`, and tests use the injected `ManualClock`.

## Consequences

- 13 fewer direct dependencies.
- Compile time rises slightly: the `redis` feature also builds the framework's Redis cache, session
  and queue drivers and `redis` with cluster/TLS features.
- Generated management tokens are `rsgw_` followed by 32 random bytes as 64 hex characters, as the
  spec asks. G01 first used `laravel::str::random(64)` (letters and digits); G07 switched to
  `laravel::crypt::Encrypter::generate_key(Cipher::Aes256Gcm)`, a public framework function that
  fills exactly 32 bytes from the OS CSPRNG (`getrandom`) and returns them as `base64:...`. The
  token module decodes them with `base64` (already a dependency) and hex-encodes them with
  `domain::to_hex`, so no dependency is added. Stored SHA-256 digests and validation are unchanged.
- Valkey values now serialize timestamps with Jiff (RFC 3339, `Z`). Old entries still parse and are
  epoch-namespaced anyway.

## Bundled versus online documentation

Where the two disagree, the bundled 0.2.0 docs and sources win:

- The online install snippets say `laravel-rust = "0.1"`. The bundled docs and the project use
  `=0.2.0`.
- Neither documents whether `laravel::now()` or the HTTP client work outside an application
  context. The 0.2.0 sources show that both require one.
- Neither documents the HTTP client's default redirect policy. The 0.2.0 source shows reqwest's
  default (redirects are followed) unless `configure_transport` changes it.
- Neither documents decompression. reqwest features enabled by 0.2.0 include no decompression.
- No other contradictions were found on the redis, database, configuration, strings, time and
  cache pages.
