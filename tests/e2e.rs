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
}
