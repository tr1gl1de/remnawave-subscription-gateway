//! Low-cardinality counters rendered in the Prometheus text format. No identifiers as labels.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct Counter(AtomicU64);

impl Counter {
    pub fn inc(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

macro_rules! metrics {
    ($($name:ident => $help:literal),* $(,)?) => {
        #[derive(Debug, Default)]
        pub struct Metrics {
            $(pub $name: Counter,)*
        }

        impl Metrics {
            pub fn render(&self, gauges: &[(&str, &str, f64)]) -> String {
                let mut out = String::new();
                $(
                    let _ = writeln!(out, "# HELP gateway_{} {}", stringify!($name), $help);
                    let _ = writeln!(out, "# TYPE gateway_{} counter", stringify!($name));
                    let _ = writeln!(out, "gateway_{}_total {}", stringify!($name), self.$name.get());
                )*
                for (name, help, value) in gauges {
                    let _ = writeln!(out, "# HELP gateway_{name} {help}");
                    let _ = writeln!(out, "# TYPE gateway_{name} gauge");
                    let _ = writeln!(out, "gateway_{name} {value}");
                }
                out
            }
        }
    };
}

metrics! {
    requests_subscription => "Subscription requests with an HWID that were evaluated",
    requests_passthrough => "Requests proxied without evaluation (no HWID, browser, asset)",
    hwid_malformed => "Requests whose HWID header did not match the documented format",
    decisions_allow => "Evaluated requests that were allowed",
    decisions_block => "Evaluated requests answered with a placeholder subscription",
    decisions_unknown => "Evaluations without a decision because storage was unavailable",
    fail_open => "Unknown decisions proxied because FAIL_OPEN_ENABLED=true",
    fail_closed => "Unknown decisions answered with 503 because FAIL_OPEN_ENABLED=false",
    l1_hits => "L1 cache hits",
    l1_misses => "L1 cache misses",
    l2_hits => "Valkey cache hits",
    l2_misses => "Valkey cache misses",
    l2_errors => "Valkey errors or timeouts",
    db_lookups => "PostgreSQL decision lookups",
    db_errors => "PostgreSQL lookup errors or timeouts",
    db_circuit_open => "Lookups skipped because the PostgreSQL circuit breaker was open",
    lookup_deadline_exceeded => "Lookups that exceeded the total deadline",
    cache_invalidation_failures => "Valkey epoch updates that failed after a committed mutation",
    upstream_errors => "Upstream connection errors or timeouts",
    upstream_responses => "Responses received from the upstream",
    render_errors => "Placeholder renders that failed and fell back to built-in defaults",
}
