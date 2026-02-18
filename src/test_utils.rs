//! Shared test utilities for worker pool testing.
//!
//! These helpers are only compiled during testing and provide
//! reusable functions for submitting jobs with or without counters.

use crate::PoolSubmit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::sleep;

/// Submit multiple jobs with counter tracking.
///
/// Useful for verifying that all submitted jobs complete.
///
/// # Panics
///
/// Panics if any job submission fails (e.g., if the pool has been shut down).
pub async fn submit_counted_jobs<P: PoolSubmit>(
    pool: &P,
    count: usize,
    sleep_ms: u64,
    counter: Arc<AtomicUsize>,
) {
    for _ in 0..count {
        let c = Arc::clone(&counter);
        pool.submit(async move {
            sleep(Duration::from_millis(sleep_ms)).await;
            c.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .unwrap();
    }
}

/// Submit multiple simple jobs without tracking.
///
/// Useful for load testing or when individual job completion tracking is not needed.
///
/// # Panics
///
/// Panics if any job submission fails (e.g., if the pool has been shut down).
pub async fn submit_simple_jobs<P: PoolSubmit>(pool: &P, count: usize, sleep_ms: u64) {
    for _ in 0..count {
        pool.submit(async move {
            sleep(Duration::from_millis(sleep_ms)).await;
        })
        .await
        .unwrap();
    }
}
