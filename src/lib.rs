pub mod errors;
pub mod pool;
mod stats;
mod wait_group;

use std::sync::Arc;

pub use errors::Error;
pub use pool::WorkerPool;
pub use stats::WorkerPoolStats;
use tokio::sync::OwnedSemaphorePermit;

use crate::{
    stats::{StatType, Stats},
    wait_group::WaitGuard,
};

/// Internal RAII guard that automatically manages a job's statistical state.
/// Ensures that stats decrement and increment safely when a job finishes or gets rejected.
struct JobGuard {
    wait_guard: Option<WaitGuard>,
    permit: Option<OwnedSemaphorePermit>,
    stats: Arc<Stats>,
}

impl JobGuard {
    /// Initializes an empty guard tied to the pool's shared statistics.
    fn new(stats: Arc<Stats>) -> Self {
        JobGuard {
            wait_guard: None,
            permit: None,
            stats,
        }
    }

    fn set_wait_guard(&mut self, guard: WaitGuard) {
        self.wait_guard = Some(guard);
        self.stats.add(1, StatType::Queued);
    }

    fn set_permit(&mut self, permit: OwnedSemaphorePermit) {
        self.permit = Some(permit);
        self.stats.sub(1, StatType::Queued);
        self.stats.add(1, StatType::Active);
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        if self.permit.is_some() {
            // Permit exists: the job successfully ran and is now finishing.
            self.stats.sub(1, StatType::Active);
            self.stats.add(1, StatType::Completed);
        } else if self.wait_guard.is_some() {
            // No permit, but queued: the job was rejected (e.g., pool shut down) before executing.
            self.stats.sub(1, StatType::Queued);
            self.stats.add(1, StatType::Rejected);
        }
    }
}
