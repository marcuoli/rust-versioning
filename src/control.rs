use crate::Result;
use anyhow::{Context, bail};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// Caller-owned cancellation and one shared deadline for a logical operation.
/// It never steals filesystem locks or attempts automatic journal recovery.
#[derive(Clone)]
pub struct Control {
    deadline: Option<Instant>,
    cancelled: Arc<AtomicBool>,
}
impl Control {
    pub fn new(timeout: Duration) -> Self {
        Self {
            deadline: Instant::now().checked_add(timeout),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
    pub fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            bail!("operation cancelled");
        }
        if self
            .deadline
            .is_none_or(|deadline| Instant::now() >= deadline)
        {
            bail!("operation deadline exceeded");
        }
        Ok(())
    }
    pub fn remaining(&self) -> Result<Duration> {
        self.check()?;
        self.deadline
            .and_then(|deadline| deadline.checked_duration_since(Instant::now()))
            .context("operation deadline exceeded")
    }
}
impl Default for Control {
    fn default() -> Self {
        Self::new(Duration::from_secs(30))
    }
}
