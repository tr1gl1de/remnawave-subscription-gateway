//! Low-cardinality counters and latency histograms rendered in the Prometheus text format. No
//! identifiers as labels; the only label is the histogram bucket bound `le`.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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

/// Upper bounds of the latency buckets, in seconds. Fixed so the series count never grows.
pub const LATENCY_BUCKETS: [f64; 14] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// A fixed-bucket latency histogram. Recording is a few relaxed atomic adds.
#[derive(Debug, Default)]
pub struct Histogram {
    /// Per-bucket counts (not cumulative); the last slot is `+Inf`.
    buckets: [AtomicU64; LATENCY_BUCKETS.len() + 1],
    sum_micros: AtomicU64,
    count: AtomicU64,
}

impl Histogram {
    pub fn observe(&self, elapsed: Duration) {
        let secs = elapsed.as_secs_f64();
        let slot = LATENCY_BUCKETS
            .iter()
            .position(|&le| secs <= le)
            .unwrap_or(LATENCY_BUCKETS.len());
        self.buckets[slot].fetch_add(1, Ordering::Relaxed);
        let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        self.sum_micros.fetch_add(micros, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    fn render(&self, out: &mut String, name: &str, help: &str) {
        let _ = writeln!(out, "# HELP gateway_{name} {help}");
        let _ = writeln!(out, "# TYPE gateway_{name} histogram");
        let mut cumulative = 0;
        for (i, le) in LATENCY_BUCKETS.iter().enumerate() {
            cumulative += self.buckets[i].load(Ordering::Relaxed);
            let _ = writeln!(out, "gateway_{name}_bucket{{le=\"{le}\"}} {cumulative}");
        }
        cumulative += self.buckets[LATENCY_BUCKETS.len()].load(Ordering::Relaxed);
        let _ = writeln!(out, "gateway_{name}_bucket{{le=\"+Inf\"}} {cumulative}");
        let sum = self.sum_micros.load(Ordering::Relaxed) as f64 / 1_000_000.0;
        let _ = writeln!(out, "gateway_{name}_sum {sum}");
        // `count` is read last and may lag the buckets by in-flight observations; report the
        // bucket total so the exposition stays self-consistent.
        let _ = writeln!(out, "gateway_{name}_count {cumulative}");
    }
}

macro_rules! metrics {
    (
        counters { $($name:ident => $help:literal),* $(,)? }
        histograms { $($hname:ident => $hhelp:literal),* $(,)? }
    ) => {
        #[derive(Debug, Default)]
        pub struct Metrics {
            $(pub $name: Counter,)*
            $(pub $hname: Histogram,)*
        }

        impl Metrics {
            pub fn render(&self, gauges: &[(&str, &str, f64)]) -> String {
                let mut out = String::new();
                $(
                    let _ = writeln!(out, "# HELP gateway_{}_total {}", stringify!($name), $help);
                    let _ = writeln!(out, "# TYPE gateway_{}_total counter", stringify!($name));
                    let _ = writeln!(out, "gateway_{}_total {}", stringify!($name), self.$name.get());
                )*
                $(
                    self.$hname.render(&mut out, stringify!($hname), $hhelp);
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
    counters {
        requests_subscription => "Subscription requests with an HWID that were evaluated",
        requests_passthrough => "Requests proxied without evaluation (no HWID, browser, asset)",
        hwid_malformed => "Requests whose HWID header did not match the documented format",
        decisions_allow => "Evaluated requests that were allowed",
        decisions_block => "Evaluated requests answered with a placeholder subscription",
        decisions_locked => "Requests answered locally because the subscription is locked to approved devices",
        decisions_unknown => "Evaluations without a decision because storage was unavailable",
        fail_open => "Unknown decisions proxied because FAIL_OPEN_ENABLED=true",
        fail_closed => "Unknown decisions answered with 503 because FAIL_OPEN_ENABLED=false",
        l1_hits => "L1 cache hits",
        l1_misses => "L1 cache misses",
        l1_stale_blocks => "Known blocks enforced from L1 past their TTL because storage could not answer",
        l2_hits => "Valkey cache hits",
        l2_misses => "Valkey cache misses",
        l2_errors => "Valkey errors or timeouts",
        db_lookups => "PostgreSQL decision lookups",
        db_errors => "PostgreSQL lookup errors or timeouts",
        db_circuit_open => "Lookups skipped because the PostgreSQL circuit breaker was open",
        lookup_deadline_exceeded => "Lookups that exceeded the total deadline",
        access_load_errors => "Failed reloads of the access policies from PostgreSQL",
        access_attempts_recorded => "Connection attempts to locked subscriptions written to the journal",
        access_attempts_dropped => "Connection attempts not journaled because the queue was full",
        access_attempts_errors => "Connection attempts not journaled because PostgreSQL could not store them",
        cache_invalidation_failures => "Valkey epoch updates that failed after a committed mutation",
        upstream_errors => "Upstream connection errors or timeouts",
        upstream_responses => "Responses received from the upstream",
        render_errors => "Placeholder renders that failed and fell back to built-in defaults",
    }
    histograms {
        policy_lookup_seconds => "Time to obtain a block decision (L1, Valkey, PostgreSQL), including unknown outcomes",
        upstream_seconds => "Time until the upstream answered with response headers, or failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_buckets_are_cumulative_and_bounded() {
        let h = Histogram::default();
        h.observe(Duration::from_micros(300)); // <= 0.0005
        h.observe(Duration::from_millis(3)); // <= 0.005
        h.observe(Duration::from_millis(3));
        h.observe(Duration::from_secs(60)); // +Inf
        assert_eq!(h.count(), 4);
        let mut out = String::new();
        h.render(&mut out, "x_seconds", "help");
        assert!(out.contains("# TYPE gateway_x_seconds histogram\n"));
        assert!(out.contains("gateway_x_seconds_bucket{le=\"0.0005\"} 1\n"));
        assert!(out.contains("gateway_x_seconds_bucket{le=\"0.0025\"} 1\n"));
        assert!(out.contains("gateway_x_seconds_bucket{le=\"0.005\"} 3\n"));
        assert!(out.contains("gateway_x_seconds_bucket{le=\"10\"} 3\n"));
        assert!(out.contains("gateway_x_seconds_bucket{le=\"+Inf\"} 4\n"));
        assert!(out.contains("gateway_x_seconds_count 4\n"));
        assert!(out.contains("gateway_x_seconds_sum 60.0063\n"));
        // Fixed series count: one line per bucket plus +Inf, sum and count.
        let series = out.lines().filter(|l| !l.starts_with('#')).count();
        assert_eq!(series, LATENCY_BUCKETS.len() + 3);
    }

    #[test]
    fn render_types_counters_and_histograms() {
        let m = Metrics::default();
        m.l1_hits.inc();
        m.policy_lookup_seconds.observe(Duration::from_micros(100));
        let out = m.render(&[("g", "a gauge", 1.0)]);
        assert!(out.contains("# TYPE gateway_l1_hits_total counter\ngateway_l1_hits_total 1\n"));
        assert!(out.contains("gateway_policy_lookup_seconds_count 1\n"));
        assert!(out.contains("# TYPE gateway_upstream_seconds histogram\n"));
        assert!(out.contains("# TYPE gateway_g gauge\ngateway_g 1\n"));
    }
}
