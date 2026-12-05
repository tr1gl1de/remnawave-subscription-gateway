//! A consecutive-failure circuit breaker with a single half-open probe.

use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Debug)]
struct Inner {
    failures: u32,
    open_until: Option<Duration>,
    probing: bool,
}

#[derive(Debug)]
pub struct CircuitBreaker {
    threshold: u32,
    cooldown: Duration,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    pub fn new(threshold: u32, cooldown: Duration) -> Self {
        Self {
            threshold: threshold.max(1),
            cooldown,
            inner: Mutex::new(Inner {
                failures: 0,
                open_until: None,
                probing: false,
            }),
        }
    }

    /// Whether a call may proceed at monotonic time `now`. After the cooldown, one caller is
    /// admitted as a probe; the others keep being rejected until it reports.
    pub fn allow(&self, now: Duration) -> bool {
        let mut g = self.inner.lock().expect("breaker lock");
        match g.open_until {
            None => true,
            Some(until) if now < until => false,
            Some(_) if g.probing => false,
            Some(_) => {
                g.probing = true;
                true
            }
        }
    }

    pub fn success(&self) {
        let mut g = self.inner.lock().expect("breaker lock");
        g.failures = 0;
        g.open_until = None;
        g.probing = false;
    }

    pub fn failure(&self, now: Duration) {
        let mut g = self.inner.lock().expect("breaker lock");
        g.failures = g.failures.saturating_add(1);
        if g.probing || g.failures >= self.threshold {
            g.open_until = Some(now + self.cooldown);
            g.probing = false;
        }
    }

    pub fn state(&self, now: Duration) -> BreakerState {
        let g = self.inner.lock().expect("breaker lock");
        match g.open_until {
            None => BreakerState::Closed,
            Some(until) if now < until => BreakerState::Open,
            Some(_) => BreakerState::HalfOpen,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn opens_after_threshold_and_probes_once() {
        let b = CircuitBreaker::new(2, 5 * S);
        assert!(b.allow(S));
        b.failure(S);
        assert_eq!(b.state(S), BreakerState::Closed);
        b.failure(S);
        assert_eq!(b.state(S), BreakerState::Open);
        assert!(!b.allow(2 * S));
        // Cooldown over: exactly one probe.
        assert!(b.allow(6 * S));
        assert!(!b.allow(6 * S));
        b.failure(6 * S);
        assert!(!b.allow(7 * S));
        assert!(b.allow(12 * S));
        b.success();
        assert_eq!(b.state(12 * S), BreakerState::Closed);
        assert!(b.allow(12 * S));
    }
}
