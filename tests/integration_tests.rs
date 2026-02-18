use bounded_worker_pool::WorkerPool;
use bounded_worker_pool::test_utils::{submit_counted_jobs, submit_simple_jobs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::sleep;

#[tokio::test]
async fn test_shutdown_waits_for_all_jobs() {
    let pool = WorkerPool::new(2);
    let cnt = Arc::new(AtomicUsize::new(0));

    submit_counted_jobs(&pool, 5, 10, Arc::clone(&cnt)).await;

    pool.shutdown().await;
    assert_eq!(cnt.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn test_single_worker_sequential_execution() {
    // with just 1 worker, jobs can't interleave
    let pool = WorkerPool::new(1);
    let log = Arc::new(tokio::sync::Mutex::new(Vec::new()));

    for i in 0..5 {
        let log = Arc::clone(&log);
        pool.submit(async move {
            sleep(Duration::from_millis(10)).await;
            log.lock().await.push(i);
        })
        .await
        .unwrap();
    }

    pool.shutdown().await;
    assert_eq!(*log.lock().await, vec![0, 1, 2, 3, 4]);
}

#[tokio::test]
async fn test_panic_does_not_crash_pool() {
    let pool = WorkerPool::new(3);
    let completed = Arc::new(AtomicUsize::new(0));

    // submit a job that panics
    pool.submit(async { panic!("oops") }).await.unwrap();

    // pool should keep working
    submit_counted_jobs(&pool, 5, 10, Arc::clone(&completed)).await;

    pool.shutdown().await;
    assert_eq!(completed.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn test_concurrent_submitters() {
    let pool = Arc::new(WorkerPool::new(4));
    let counter = Arc::new(AtomicUsize::new(0));
    let mut handles = vec![];

    // spawn 10 tasks that each submit 10 jobs
    for _ in 0..10 {
        let pool = Arc::clone(&pool);
        let counter = Arc::clone(&counter);
        handles.push(tokio::spawn(async move {
            for _ in 0..10 {
                let c = Arc::clone(&counter);
                pool.submit(async move {
                    sleep(Duration::from_millis(5)).await;
                    c.fetch_add(1, Ordering::SeqCst);
                })
                .await
                .unwrap();
            }
        }));
    }

    for h in handles {
        h.await.unwrap();
    }

    Arc::try_unwrap(pool).unwrap().shutdown().await;
    assert_eq!(counter.load(Ordering::SeqCst), 100);
}

#[tokio::test]
async fn test_backpressure_prevents_unbounded_queueing() {
    let max_workers = 2;
    let pool = WorkerPool::new(max_workers);
    let num_jobs = 6;

    // Record when each submit() call completes (returns from .await)
    let mut submit_times = Vec::new();
    let start = std::time::Instant::now();

    for _ in 0..num_jobs {
        submit_simple_jobs(&pool, 1, 50).await;
        submit_times.push(start.elapsed());
    }

    pool.shutdown().await;

    // With max_workers=2 and channel_capacity=2, the first 4 submissions
    // should return instantly (2 workers + 2 buffered in channel).
    // However, the dispatcher pulls from the channel very quickly, so we often
    // see 4 instant submissions before the 5th one blocks.

    // First 4 should be relatively fast (< 1ms)
    for (i, &time) in submit_times.iter().enumerate().take(4) {
        assert!(
            time < Duration::from_millis(1),
            "submission {} should not block significantly, took {:?}",
            i,
            time
        );
    }

    // The 6th submission must wait for a worker to finish (~50ms)
    assert!(
        submit_times[4] >= Duration::from_millis(40),
        "submission 4 should block due to backpressure, only took {:?}",
        submit_times[4]
    );

    println!(
        "✓ Backpressure working: submission 4 blocked for {:?}",
        submit_times[4]
    );
}

#[tokio::test]
async fn test_high_throughput_stress() {
    // stress test: lots of workers, lots of jobs
    // validates pool handles high concurrency without deadlock or job loss
    let pool = WorkerPool::new(100);
    let counter = Arc::new(AtomicUsize::new(0));

    submit_counted_jobs(&pool, 1000, 0, Arc::clone(&counter)).await;

    pool.shutdown().await;
    assert_eq!(counter.load(Ordering::SeqCst), 1000);
}
