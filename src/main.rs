use test_bounded_async_worker_pool::WorkerPool;
use tokio::time::{Duration, sleep};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Initialize pool with 3 concurrent slots and queue capacity of 10
    let pool = WorkerPool::new(3, 10);

    println!("Submitting jobs to pool...");
    for i in 0..15 {
        pool.submit(async move {
            println!("Starting job {}", i);
            sleep(Duration::from_millis(500)).await;
            println!("Finished job {}", i);
        })
        .await?;
    }

    println!("Waiting for shutdown...");
    pool.shutdown().await;
    println!("Graceful shutdown complete.");

    Ok(())
}
