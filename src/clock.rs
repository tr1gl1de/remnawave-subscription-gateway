//! Injected time: UTC wall clock for expiries, monotonic offsets for durations.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use time::OffsetDateTime;

pub trait Clock: Send + Sync + 'static {
    /// Wall-clock UTC time, used for block expiry.
    fn now(&self) -> OffsetDateTime;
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
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn mono(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// A deterministic clock for tests. Advancing it moves both wall and monotonic time.
pub struct ManualClock {
    inner: Mutex<(OffsetDateTime, Duration)>,
}

impl ManualClock {
    pub fn new(start: OffsetDateTime) -> Self {
        Self {
            inner: Mutex::new((start, Duration::ZERO)),
        }
    }

    pub fn advance(&self, by: Duration) {
        let mut g = self.inner.lock().expect("clock lock");
        g.0 += by;
        g.1 += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> OffsetDateTime {
        self.inner.lock().expect("clock lock").0
    }

    fn mono(&self) -> Duration {
        self.inner.lock().expect("clock lock").1
    }
}
