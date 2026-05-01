use test_bounded_async_worker_pool::WorkerPool;
use tokio::time::{Duration, sleep};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pool = WorkerPool::new(3, 10);

    println!("Submitting jobs to pool...");
    for i in 0..10 {
        pool.submit(async move {
            println!("Starting job {}", i);
            sleep(Duration::from_millis(500)).await;
            println!("Finished job {}", i);
        })
        .await?;
    }

    Ok(())
}
