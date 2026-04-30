use test_bounded_async_worker_pool::WorkerPool;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Initializing structure
    let _pool = WorkerPool::new(3, 10);
    println!("Worker pool structure initialized.");
    Ok(())
}
