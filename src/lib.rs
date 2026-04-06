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
    stats::{StatOp, StatType, Stats},
    wait_group::WaitGuard,
};

/// Internal RAII guard that automatically manages a job's statistical state.
/// Ensures that stats decrement and increment safely when a job finishes or gets rejected.
struct JobGuard {
    wait_guard: Option<WaitGuard>,
    permit: Option<OwnedSemaphorePermit>,
    stats: Arc<Stats>,
    state: JobState,
}

impl JobGuard {
    /// Initializes an empty guard tied to the pool's shared statistics.
    fn new(stats: Arc<Stats>) -> Self {
        stats.update(StatOp::Add(1, StatType::Received));
        Self {
            stats,
            permit: None,
            wait_guard: None,
            state: JobState::Received,
        }
    }

    // set wait guard and update state/stats
    fn set_wait_guard(&mut self, guard: WaitGuard) {
        self.wait_guard = Some(guard);
        self.set_state(JobState::Queued);
    }

    // set permit and update state/stats
    fn set_permit(&mut self, permit: OwnedSemaphorePermit) {
        self.permit = Some(permit);
        self.set_state(JobState::Active);
    }

    // set state and update stats based on state change
    fn set_state(&mut self, state: JobState) {
        self.state = state;
        match &self.state {
            JobState::Received => self.stats.update(StatOp::Add(1, StatType::Received)),
            JobState::Queued => self.stats.update(StatOp::Add(1, StatType::Queued)),
            JobState::Active => {
                self.stats.update(StatOp::Add(1, StatType::Active));
                self.stats.update(StatOp::Sub(1, StatType::Queued));
            }
            JobState::Completed => {
                self.stats.update(StatOp::Add(1, StatType::Completed));
                self.stats.update(StatOp::Sub(1, StatType::Active));
            }
        }
    }

    // set job complete and update stats
    fn set_job_complete(&mut self) {
        self.set_state(JobState::Completed);
    }
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        // Only handle abnormal terminations.
        // Note: The two updates are not atomic and get_stats might be called
        // in between, seeing inconsistent values. For telemetry, that's acceptable.
        match &self.state {
            JobState::Queued => {
                // the job was rejected (e.g., pool shut down) before executing.
                self.stats.update(StatOp::Sub(1, StatType::Queued));
                self.stats.update(StatOp::Add(1, StatType::Rejected));
            }
            JobState::Active => {
                // the job panicked/exited abnormally while executing.
                self.stats.update(StatOp::Sub(1, StatType::Active));
                self.stats.update(StatOp::Add(1, StatType::Failed));
            }
            _ => {}
        }
    }
}

#[derive(Debug)]
pub(crate) enum JobState {
    Received,
    Queued,
    Active,
    Completed,
}
