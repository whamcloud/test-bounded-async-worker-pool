use bounded_worker_pool::WorkerPool;
use std::sync::Arc;
use tokio::{
    sync::Mutex,
    time::{sleep, Duration},
};

#[tokio::test]
async fn backpressure_under_load() {
    let pool = WorkerPool::new(1, 1);
    let counter = Arc::new(Mutex::new(0));

    for _ in 0..3 {
        let c = Arc::clone(&counter);
        pool.submit(async move {
            sleep(Duration::from_millis(50)).await;
            let mut lock = c.lock().await;
            *lock += 1;
        })
        .await
        .expect("submit should succeed");
    }

    pool.shutdown().await;

    assert_eq!(*counter.lock().await, 3);
}