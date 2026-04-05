use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use test_bounded_async_worker_pool::WorkerPool;
use tokio::time::{Duration, sleep};

#[tokio::test]
async fn test_pool_e2e_static_dispatch() {
    let pool = WorkerPool::new(5);
    let counter = Arc::new(AtomicUsize::new(0));

    for _ in 0..20 {
        let cnt = counter.clone();
        pool.submit(async move {
            cnt.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect("Failed to submit job");
    }

    pool.shutdown().await;
    assert_eq!(counter.load(Ordering::SeqCst), 20);

    let stats = pool.get_stats();
    assert_eq!(stats.received_jobs, 20);
    assert_eq!(stats.completed_jobs, 20);
    assert_eq!(stats.active_jobs, 0);
    assert_eq!(stats.queued_jobs, 0);
    assert_eq!(stats.rejected_jobs, 0);
    assert_eq!(stats.failed_jobs, 0);
}

#[tokio::test]
async fn test_pool_e2e_dynamic_dispatch() {
    let pool = WorkerPool::new(5);
    let counter = Arc::new(AtomicUsize::new(0));

    for _ in 0..20 {
        let cnt = counter.clone();
        let job = Box::pin(async move {
            cnt.fetch_add(1, Ordering::SeqCst);
        });

        pool.submit(job)
            .await
            .expect("Failed to submit dynamic job");
    }

    pool.shutdown().await;
    assert_eq!(counter.load(Ordering::SeqCst), 20);

    let stats = pool.get_stats();
    assert_eq!(stats.received_jobs, 20);
    assert_eq!(stats.completed_jobs, 20);
    assert_eq!(stats.active_jobs, 0);
    assert_eq!(stats.queued_jobs, 0);
    assert_eq!(stats.rejected_jobs, 0);
    assert_eq!(stats.failed_jobs, 0);
}

struct TaskProcessor {
    processed: Arc<AtomicUsize>,
}

impl TaskProcessor {
    fn new() -> Self {
        Self {
            processed: Arc::new(AtomicUsize::new(0)),
        }
    }

    async fn execute_task(&self, delay_ms: u64) {
        sleep(Duration::from_millis(delay_ms)).await;
        self.processed.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn test_pool_e2e_object_method_as_job() {
    let pool = WorkerPool::new(10);
    let processor = Arc::new(TaskProcessor::new());

    for _ in 0..50 {
        let proc = processor.clone();
        pool.submit(async move {
            proc.execute_task(1).await;
        })
        .await
        .expect("Failed to submit job");
    }

    pool.shutdown().await;
    assert_eq!(processor.processed.load(Ordering::SeqCst), 50);

    let stats = pool.get_stats();
    assert_eq!(stats.received_jobs, 50);
    assert_eq!(stats.completed_jobs, 50);
    assert_eq!(stats.active_jobs, 0);
    assert_eq!(stats.queued_jobs, 0);
    assert_eq!(stats.rejected_jobs, 0);
    assert_eq!(stats.failed_jobs, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_pool_e2e_scale_and_resize() {
    let pool = WorkerPool::new(200);
    let counter = Arc::new(AtomicUsize::new(0));

    // 50,000 highly concurrent jobs
    for _ in 0..50_000 {
        let cnt = counter.clone();
        pool.submit(async move {
            tokio::task::yield_now().await;
            cnt.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect("Failed to submit job");
    }

    // Shrink the pool while jobs are waiting
    pool.resize(10).await;

    // Check if downsize actually took effect
    assert_eq!(pool.capacity(), 10);

    // Queue some more jobs given restricted concurrency limit
    for _ in 0..1_000 {
        let cnt = counter.clone();
        pool.submit(async move {
            cnt.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect("Failed to submit job");
    }

    pool.shutdown().await;

    // Validate every single job finished
    assert_eq!(counter.load(Ordering::SeqCst), 51_000);

    let stats = pool.get_stats();
    assert_eq!(stats.received_jobs, 51_000);
    assert_eq!(stats.completed_jobs, 51_000);
    assert_eq!(stats.active_jobs, 0);
    assert_eq!(stats.queued_jobs, 0);
    assert_eq!(stats.rejected_jobs, 0);
    assert_eq!(stats.failed_jobs, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_pool_e2e_scale_resize_and_submit_after_shutdown() {
    let pool = WorkerPool::new(200);
    let counter = Arc::new(AtomicUsize::new(0));

    // 50,000 highly concurrent jobs
    for _ in 0..50_000 {
        let cnt = counter.clone();
        pool.submit(async move {
            tokio::task::yield_now().await;
            cnt.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .expect("Failed to submit job");
    }

    // Shrink the pool while jobs are waiting
    pool.resize(10).await;

    // Check if downsize actually took effect
    assert_eq!(pool.capacity(), 10);

    // Queue some more jobs given restricted concurrency limit
    for i in 0..1_000 {
        let cnt = counter.clone();
        pool.submit(async move {
            cnt.fetch_add(1, Ordering::SeqCst);
            if i % 500 == 0 {
                panic!("Job {} failed", i);
            }
        })
        .await
        .expect("Failed to submit job");
    }

    pool.shutdown().await;

    // Validate every single job finished
    assert_eq!(counter.load(Ordering::SeqCst), 51_000);

    // Submit jobs after shutdown
    for _ in 0..1_000 {
        let cnt = counter.clone();
        pool.submit(async move {
            cnt.fetch_add(1, Ordering::SeqCst);
        })
        .await
        .unwrap_err();
    }

    let stats = pool.get_stats();
    assert_eq!(stats.received_jobs, 52_000); // 50k + 1k + 1k
    assert_eq!(stats.completed_jobs, 50_998); // 50k + (1k - 2 failed)
    assert_eq!(stats.active_jobs, 0);
    assert_eq!(stats.queued_jobs, 0);
    assert_eq!(stats.rejected_jobs, 1_000); // 1k jobs rejected after shutdown
    assert_eq!(stats.failed_jobs, 2); // 2 jobs failed in the second batch
}
