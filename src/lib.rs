use futures::future::BoxFuture;
use std::future::Future;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

/// Boxed asynchronous job with no return value.
pub type Job = BoxFuture<'static, ()>;

#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    #[error("Pool is closed")]
    PoolClosed,
}

/// A thread-safe, bounded worker pool for asynchronous task execution.
pub struct WorkerPool {
    sender: mpsc::Sender<Job>,
    workers: JoinSet<()>,
}

impl WorkerPool {
    /// Creates a new pool with fixed concurrency and queue capacity.
    pub fn new(concurrency: usize, queue_limit: usize) -> Self {
        let (sender, receiver) = mpsc::channel::<Job>(queue_limit);
        let mut workers = JoinSet::new();
        let receiver = std::sync::Arc::new(tokio::sync::Mutex::new(receiver));

        for _ in 0..concurrency {
            let receiver = receiver.clone();
            workers.spawn(async move {
                loop {
                    let job = {
                        let mut lock = receiver.lock().await;
                        lock.recv().await
                    };

                    match job {
                        Some(job) => job.await,
                        None => break,
                    }
                }
            });
        }

        Self { sender, workers }
    }

    /// Submits a job to the pool. Awaits if the queue is at capacity.
    pub async fn submit<F>(&self, f: F) -> Result<(), PoolError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.sender
            .send(Box::pin(f))
            .await
            .map_err(|_| PoolError::PoolClosed)
    }

    /// Shuts down the pool (stub for now).
    pub async fn shutdown(self) {
        // Implementation for graceful drainage will follow
    }
}
