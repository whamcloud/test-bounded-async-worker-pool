use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// A public snapshot of the pool's current operational state at a specific moment.
///
/// NOTE: Stat updates are applied sequentially to independent atomic counters.
/// Because these updates are not wrapped in a single transaction, instantaneous snapshots
/// might show slight temporal inconsistencies (e.g., a job removed from `active` but not
/// yet appearing in `completed`). These resolve instantly and should be considered
/// perfectly acceptable for async telemetry workloads.
#[derive(Debug)]
pub struct WorkerPoolStats {
    /// Jobs received by the pool.
    pub received_jobs: usize,
    /// Jobs natively executing right now.
    pub active_jobs: usize,
    /// Jobs submitted but still waiting for an open permit to start.
    pub queued_jobs: usize,
    /// Jobs that successfully finished execution.
    pub completed_jobs: usize,
    /// Jobs that were blocked and rejected (usually due to pool shutdown).
    pub rejected_jobs: usize,
    /// Jobs that panicked/exited abnormally while executing.
    pub failed_jobs: usize,
}

/// Internal thread-safe counters used to track ongoing stats.
#[derive(Default)]
pub(crate) struct Stats {
    received_job: AtomicUsize,
    active_jobs: AtomicUsize,
    queued_jobs: AtomicUsize,
    completed_jobs: AtomicUsize,
    rejected_jobs: AtomicUsize,
    failed_jobs: AtomicUsize,
}

impl From<Arc<Stats>> for WorkerPoolStats {
    fn from(stat: Arc<Stats>) -> Self {
        Self {
            received_jobs: stat.received_job.load(Ordering::Relaxed),
            active_jobs: stat.active_jobs.load(Ordering::Relaxed),
            queued_jobs: stat.queued_jobs.load(Ordering::Relaxed),
            completed_jobs: stat.completed_jobs.load(Ordering::Relaxed),
            rejected_jobs: stat.rejected_jobs.load(Ordering::Relaxed),
            failed_jobs: stat.failed_jobs.load(Ordering::Relaxed),
        }
    }
}

/// The type of stat counter to update.
pub(crate) enum StatType {
    Received,
    Active,
    Queued,
    Completed,
    Rejected,
    Failed,
}

/// The operation to perform on the stats.
pub(crate) enum StatOp {
    /// Adds a count to a specific stat type.
    Add(usize, StatType),
    /// Subtracts a count from a specific stat type.
    Sub(usize, StatType),
}

impl Stats {
    /// Updates the stats based on the given operation.
    pub(crate) fn update(&self, op: StatOp) {
        match op {
            StatOp::Add(count, stat_type) => self.add(count, stat_type),
            StatOp::Sub(count, stat_type) => self.sub(count, stat_type),
        }
    }

    fn add(&self, count: usize, stat_type: StatType) {
        match stat_type {
            StatType::Received => self.received_job.fetch_add(count, Ordering::Relaxed),
            StatType::Queued => self.queued_jobs.fetch_add(count, Ordering::Relaxed),
            StatType::Active => self.active_jobs.fetch_add(count, Ordering::Relaxed),
            StatType::Completed => self.completed_jobs.fetch_add(count, Ordering::Relaxed),
            StatType::Rejected => self.rejected_jobs.fetch_add(count, Ordering::Relaxed),
            StatType::Failed => self.failed_jobs.fetch_add(count, Ordering::Relaxed),
        };
    }

    fn sub(&self, count: usize, stat_type: StatType) {
        match stat_type {
            StatType::Active => self.active_jobs.fetch_sub(count, Ordering::Relaxed),
            StatType::Queued => self.queued_jobs.fetch_sub(count, Ordering::Relaxed),
            _ => return,
        };
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_stats_add_sub() {
        let stats = Arc::new(Stats::default());

        // Test addition
        stats.add(10, StatType::Active);
        stats.add(5, StatType::Queued);
        stats.add(20, StatType::Completed);
        stats.add(2, StatType::Rejected);

        let s1: WorkerPoolStats = stats.clone().into();
        assert_eq!(s1.active_jobs, 10);
        assert_eq!(s1.queued_jobs, 5);
        assert_eq!(s1.completed_jobs, 20);
        assert_eq!(s1.rejected_jobs, 2);

        // Test subtraction
        stats.sub(3, StatType::Active);
        stats.sub(4, StatType::Queued);
        stats.sub(5, StatType::Completed);
        stats.sub(1, StatType::Rejected); // sub on rejected should do nothing

        let s2: WorkerPoolStats = stats.into();
        assert_eq!(s2.active_jobs, 7);
        assert_eq!(s2.queued_jobs, 1);
        assert_eq!(s2.completed_jobs, 20);
        assert_eq!(s2.rejected_jobs, 2); // Remains 2
    }

    #[test]
    fn test_stats_concurrent() {
        let stats = Arc::new(Stats::default());
        let mut handles = vec![];

        for _ in 0..10 {
            let stats_clone = stats.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..1000 {
                    stats_clone.add(1, StatType::Active);
                    stats_clone.add(1, StatType::Completed);
                }
            }));
        }

        for handle in handles {
            handle.join().unwrap();
        }

        let s: WorkerPoolStats = stats.into();
        assert_eq!(s.active_jobs, 10_000);
        assert_eq!(s.completed_jobs, 10_000);
    }
}
