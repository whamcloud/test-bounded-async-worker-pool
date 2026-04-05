use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use test_bounded_async_worker_pool::WorkerPool;

#[tokio::test]
async fn test_pool_e2e_basic_submission() {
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
