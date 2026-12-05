//! Injected time: UTC wall clock for expiries, monotonic offsets for durations.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use laravel::time::Timestamp;

pub trait Clock: Send + Sync + 'static {
    /// Wall-clock UTC time, used for block expiry.
    fn now(&self) -> Timestamp;
    /// Monotonic time since an arbitrary origin, used for TTLs and breakers.
    fn mono(&self) -> Duration;
}

pub struct SystemClock {
    origin: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        // `laravel::now()` needs an application context, which the subscription hot path
        // doesn't run in; the injected clock already gives tests control over time.
        Timestamp::now()
    }

    fn mono(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// A deterministic clock for tests. Advancing it moves both wall and monotonic time.
pub struct ManualClock {
    inner: Mutex<(Timestamp, Duration)>,
}

impl ManualClock {
    pub fn new(start: Timestamp) -> Self {
        Self {
            inner: Mutex::new((start, Duration::ZERO)),
        }
    }

    pub fn advance(&self, by: Duration) {
        let mut g = self.inner.lock().expect("clock lock");
        g.0 = g.0.checked_add(by).expect("manual clock stays in range");
        g.1 += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        self.inner.lock().expect("clock lock").0
    }

    fn mono(&self) -> Duration {
        self.inner.lock().expect("clock lock").1
    }
}
