use bounded_worker_pool::resizable::ResizableWorkerPool;
use std::time::Duration;
use tokio::time::sleep;

#[tokio::main]
async fn main() {
    let pool = ResizableWorkerPool::new(3);

    for i in 0..15 {
        pool.submit(async move {
            sleep(Duration::from_millis((i % 3 + 1) * 100)).await;
        })
        .await
        .unwrap();

        if i % 5 == 4 {
            println!("metrics: {}", pool.metrics());
        }
    }

    // scale up midway through remaining work isn't affected
    pool.resize(6).await.unwrap();

    let m = pool.shutdown().await;
    println!("final: {m}");
}
