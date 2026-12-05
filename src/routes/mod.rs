//! Route files. `api` is served under `/api/v1` (management, bearer auth); `ops` has
//! `/healthz`, `/readyz` and `/metrics` outside the API prefix (loopback/compose only).

pub mod api;
pub mod ops;
