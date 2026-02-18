use bounded_worker_pool::resizable::ResizableWorkerPool;
use bounded_worker_pool::test_utils::{submit_counted_jobs, submit_simple_jobs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::sleep;

#[tokio::test]
async fn test_resize_between_job_batches() {
    let pool = ResizableWorkerPool::new(2);
    let total = Arc::new(AtomicUsize::new(0));

    // first batch with 2 workers
    submit_counted_jobs(&pool, 5, 100, Arc::clone(&total)).await;

    // resize to 5 workers
    pool.resize(5).await.unwrap();

    // second batch with 5 workers
    submit_counted_jobs(&pool, 5, 100, Arc::clone(&total)).await;

    pool.shutdown().await;
    assert_eq!(total.load(Ordering::SeqCst), 10);
}

#[tokio::test]
async fn test_metrics_submitted_and_completed() {
    let pool = ResizableWorkerPool::new(4);

    submit_simple_jobs(&pool, 15, 10).await;

    let metrics = pool.metrics();
    assert_eq!(metrics.submitted, 15);

    let final_metrics = pool.shutdown().await;
    assert_eq!(final_metrics.submitted, 15);
    assert_eq!(final_metrics.completed, 15);
    assert!(final_metrics.active == 0)
}

#[tokio::test]
async fn test_metrics_active_count_bounded() {
    let pool = ResizableWorkerPool::new(2);

    // submit more jobs than workers
    submit_simple_jobs(&pool, 5, 200).await;

    sleep(Duration::from_millis(50)).await;

    let m = pool.metrics();
    // should never exceed pool size
    assert!(m.active <= 2, "active count {} exceeds pool size", m.active);
    assert!(m.active > 0, "expected at least one active job");

    let final_metrics = pool.shutdown().await;
    assert_eq!(
        final_metrics.to_string(),
        String::from("Submitted=5 Active=0 Queued=0 Completed=5")
    );
}

#[tokio::test]
async fn test_resize_sequence() {
    let pool = ResizableWorkerPool::new(2);

    assert_eq!(pool.max_workers().await, 2);

    pool.resize(8).await.unwrap();
    assert_eq!(pool.max_workers().await, 8);

    pool.resize(4).await.unwrap();
    assert_eq!(pool.max_workers().await, 4);

    pool.shutdown().await;
}

#[tokio::test]
async fn test_metrics_queued_tracking() {
    let pool = ResizableWorkerPool::new(2);

    // fill up the workers with long-running jobs
    submit_simple_jobs(&pool, 2, 200).await;

    sleep(Duration::from_millis(10)).await;

    // these should get queued
    submit_simple_jobs(&pool, 3, 10).await;

    let m = pool.metrics();
    assert!(m.queued > 0, "expected queued jobs, got {}", m.queued);

    pool.shutdown().await;
}

#[tokio::test]
async fn test_resize_under_concurrent_load() {
    // this is the stress test - lots of concurrent submitters + resizing
    let pool = Arc::new(ResizableWorkerPool::new(2));
    let count = Arc::new(AtomicUsize::new(0));

    let mut handles = vec![];
    for _ in 0..5 {
        let p = Arc::clone(&pool);
        let c = Arc::clone(&count);
        handles.push(tokio::spawn(async move {
            for _ in 0..10 {
                let c2 = Arc::clone(&c);
                p.submit(async move {
                    sleep(Duration::from_millis(5)).await;
                    c2.fetch_add(1, Ordering::SeqCst);
                })
                .await
                .unwrap();
            }
        }));
    }

    // resize while jobs are running
    tokio::spawn({
        let p = Arc::clone(&pool);
        async move {
            sleep(Duration::from_millis(20)).await;
            p.resize(8).await.unwrap();
            sleep(Duration::from_millis(20)).await;
            p.resize(4).await.unwrap();
        }
    });

    for h in handles {
        h.await.unwrap();
    }

    let pool = Arc::try_unwrap(pool).unwrap();
    pool.shutdown().await;
    assert_eq!(count.load(Ordering::SeqCst), 50);
}
