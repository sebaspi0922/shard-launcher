//! How often something is allowed.

use std::time::Duration;

use tokio::time::Instant;

/// `burst` at once and then one more every `every`.
#[derive(Debug)]
pub(crate) struct Bucket {
    burst: u32,
    every: Duration,
    left: u32,
    since: Instant,
}

impl Bucket {
    pub fn new(burst: u32, every: Duration) -> Self {
        Self {
            burst,
            every,
            left: burst,
            since: Instant::now(),
        }
    }

    /// Takes one; `false` if there are none left.
    pub fn take(&mut self) -> bool {
        let back = self.since.elapsed().as_nanos() / self.every.as_nanos().max(1);
        if back > 0 {
            self.left = (u128::from(self.left) + back).min(u128::from(self.burst)) as u32;
            self.since = Instant::now();
        }
        let ok = self.left > 0;
        self.left = self.left.saturating_sub(1);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_burst_and_then_slowly() {
        let mut b = Bucket::new(3, Duration::from_secs(10));
        assert_eq!(
            [b.take(), b.take(), b.take(), b.take()],
            [true, true, true, false]
        );
        tokio::time::advance(Duration::from_secs(9)).await;
        assert!(!b.take());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(b.take());
        assert!(!b.take());
        // A long wait does not save up more than the burst.
        tokio::time::advance(Duration::from_secs(86_400)).await;
        assert_eq!(
            [b.take(), b.take(), b.take(), b.take()],
            [true, true, true, false]
        );
    }
}
