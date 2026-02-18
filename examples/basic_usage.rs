use bounded_worker_pool::WorkerPool;
use std::time::Duration;
use tokio::time::sleep;

#[tokio::main]
async fn main() {
    let pool = WorkerPool::new(4);

    for i in 0..10 {
        pool.submit(async move {
            println!("job {i} starting");
            sleep(Duration::from_millis(300)).await;
            println!("job {i} done");
        })
        .await
        .unwrap();
    }

    pool.shutdown().await;
    println!("all done");
}
