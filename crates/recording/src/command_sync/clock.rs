use std::time::Duration;

use async_trait::async_trait;

#[async_trait]
pub trait MonotonicClock: Send + Sync {
    /// Returns elapsed monotonic time from an arbitrary process-local origin.
    fn now(&self) -> Duration;

    /// Sleeps using the same monotonic time source.
    async fn sleep(&self, duration: Duration);
}

#[derive(Debug, Clone)]
pub struct TokioMonotonicClock {
    origin: tokio::time::Instant,
}

impl Default for TokioMonotonicClock {
    fn default() -> Self {
        Self {
            origin: tokio::time::Instant::now(),
        }
    }
}

#[async_trait]
impl MonotonicClock for TokioMonotonicClock {
    fn now(&self) -> Duration {
        tokio::time::Instant::now().duration_since(self.origin)
    }

    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}
