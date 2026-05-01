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
    ///
    /// - `concurrency`: Maximum number of jobs executing simultaneously.
    /// - `queue_limit`: Buffer size for pending jobs before backpressure is applied.
    pub fn new(concurrency: usize, queue_limit: usize) -> Self {
        let (sender, receiver) = mpsc::channel::<Job>(queue_limit);
        let mut workers = JoinSet::new();
        let receiver = std::sync::Arc::new(tokio::sync::Mutex::new(receiver));

        for _ in 0..concurrency {
            let receiver = receiver.clone();
            workers.spawn(async move {
                loop {
                    // Shared receiver access for worker tasks
                    let job = {
                        let mut lock = receiver.lock().await;
                        lock.recv().await
                    };

                    match job {
                        Some(job) => job.await,
                        None => break, // Channel closed and empty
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

    /// Shuts down the pool, waiting for all queued and in-flight jobs to finish.
    pub async fn shutdown(mut self) {
        // Dropping the sender signals workers to exit once the queue is drained
        drop(self.sender);
        while self.workers.join_next().await.is_some() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::time::{Duration, sleep};

    #[tokio::test]
    async fn test_execution() {
        let pool = WorkerPool::new(2, 5);
        let counter = Arc::new(AtomicUsize::new(0));

        for _ in 0..5 {
            let c = counter.clone();
            pool.submit(async move {
                c.fetch_add(1, Ordering::SeqCst);
            })
            .await
            .unwrap();
        }

        pool.shutdown().await;
        assert_eq!(counter.load(Ordering::SeqCst), 5);
    }

    #[tokio::test]
    async fn test_concurrency() {
        let pool = WorkerPool::new(2, 5);
        let active = Arc::new(AtomicUsize::new(0));
        let max_observed = Arc::new(AtomicUsize::new(0));

        for _ in 0..10 {
            let a = active.clone();
            let m = max_observed.clone();
            pool.submit(async move {
                let current = a.fetch_add(1, Ordering::SeqCst) + 1;

                let mut prev = m.load(Ordering::SeqCst);
                while current > prev {
                    if m.compare_exchange(prev, current, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        break;
                    }
                    prev = m.load(Ordering::SeqCst);
                }

                sleep(Duration::from_millis(50)).await;
                a.fetch_sub(1, Ordering::SeqCst);
            })
            .await
            .unwrap();
        }

        pool.shutdown().await;
        assert!(max_observed.load(Ordering::SeqCst) <= 2);
    }
}
