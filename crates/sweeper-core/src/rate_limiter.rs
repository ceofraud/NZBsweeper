//! Token bucket shared by every connection. A `None` rate means unlimited.

use std::time::{Duration, Instant};

use parking_lot::Mutex;

pub struct RateLimiter {
    state: Mutex<State>,
}

struct State {
    bytes_per_second: Option<i64>,
    tokens: f64,
    last: Instant,
}

impl Default for RateLimiter {
    fn default() -> Self {
        RateLimiter { state: Mutex::new(State { bytes_per_second: None, tokens: 0.0, last: Instant::now() }) }
    }
}

impl RateLimiter {
    pub fn set_rate(&self, rate: Option<i64>) {
        let mut s = self.state.lock();
        if s.bytes_per_second == rate {
            return;
        }
        s.bytes_per_second = rate;
        s.tokens = rate.unwrap_or(0) as f64;
        s.last = Instant::now();
    }

    /// Charges `bytes` against the bucket and returns how long the caller has to wait.
    fn charge(&self, bytes: usize) -> Option<Duration> {
        let mut s = self.state.lock();
        let rate = s.bytes_per_second.filter(|r| *r > 0)? as f64;
        let now = Instant::now();
        let elapsed = now.duration_since(s.last).as_secs_f64();
        s.last = now;
        // Allow at most one second of burst.
        s.tokens = (s.tokens + elapsed * rate).min(rate) - bytes as f64;
        (s.tokens < 0.0).then(|| Duration::from_secs_f64(-s.tokens / rate))
    }

    /// Sleeps when the connections are ahead of the limit.
    pub async fn consume(&self, bytes: usize) {
        if let Some(wait) = self.charge(bytes) {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn holds_the_rate() {
        runtime().block_on(async {
            let limiter = RateLimiter::default();
            limiter.set_rate(Some(1_000_000));
            let start = Instant::now();
            // One second of burst is free; the extra 0.5 MB must take about half a second.
            for _ in 0..15 {
                limiter.consume(100_000).await;
            }
            let elapsed = start.elapsed();
            assert!(elapsed >= Duration::from_millis(400), "{elapsed:?}");
            assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
        });
    }

    #[test]
    fn unlimited_never_waits() {
        runtime().block_on(async {
            let limiter = RateLimiter::default();
            limiter.set_rate(None);
            let start = Instant::now();
            for _ in 0..100 {
                limiter.consume(10_000_000).await;
            }
            assert!(start.elapsed() < Duration::from_millis(100));
        });
    }
}
