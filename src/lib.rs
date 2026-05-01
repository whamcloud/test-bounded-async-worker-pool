use futures::future::BoxFuture;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinSet;

/// Boxed asynchronous job with no return value.
pub type Job = BoxFuture<'static, ()>;

/// Internal message type for the worker pool.
enum Message {
    Task(Job),
    Terminate,
}

/// Public metrics snapshot.
#[derive(Debug, Clone, Copy)]
pub struct PoolMetrics {
    pub active: usize,
    pub queued: usize,
    pub completed: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    #[error("Pool is closed")]
    PoolClosed,
}

/// A thread-safe, bounded worker pool for asynchronous task execution.
pub struct WorkerPool {
    sender: mpsc::Sender<Message>,
    workers: JoinSet<()>,
    concurrency: Arc<AtomicUsize>,
    receiver: Arc<Mutex<mpsc::Receiver<Message>>>,
    metrics: Arc<MetricsInternal>,
}

struct MetricsInternal {
    active: AtomicUsize,
    queued: AtomicUsize,
    completed: AtomicUsize,
}

impl WorkerPool {
    /// Creates a new pool with fixed concurrency and queue capacity.
    pub fn new(concurrency: usize, queue_limit: usize) -> Self {
        let (sender, receiver) = mpsc::channel(queue_limit);
        let receiver = Arc::new(Mutex::new(receiver));
        let metrics = Arc::new(MetricsInternal {
            active: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
        });

        let workers = JoinSet::new();
        let concurrency_atomic = Arc::new(AtomicUsize::new(concurrency));

        let mut pool = Self {
            sender,
            workers,
            concurrency: concurrency_atomic,
            receiver,
            metrics,
        };

        for _ in 0..concurrency {
            pool.spawn_worker();
        }

        pool
    }

    fn spawn_worker(&mut self) {
        let receiver = self.receiver.clone();
        let metrics = self.metrics.clone();

        self.workers.spawn(async move {
            loop {
                // Shared receiver access for worker tasks
                let msg = {
                    let mut lock = receiver.lock().await;
                    lock.recv().await
                };

                match msg {
                    Some(Message::Task(job)) => {
                        metrics.queued.fetch_sub(1, Ordering::SeqCst);
                        metrics.active.fetch_add(1, Ordering::SeqCst);
                        job.await;
                        metrics.active.fetch_sub(1, Ordering::SeqCst);
                        metrics.completed.fetch_add(1, Ordering::SeqCst);
                    }
                    // Receive Terminate message OR channel closed
                    Some(Message::Terminate) | None => break,
                }
            }
        });
    }

    /// Submits a job to the pool. Awaits if the queue is at capacity.
    pub async fn submit<F>(&self, f: F) -> Result<(), PoolError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.metrics.queued.fetch_add(1, Ordering::SeqCst);
        self.sender
            .send(Message::Task(Box::pin(f)))
            .await
            .map_err(|_| PoolError::PoolClosed)
    }

    /// Dynamically resizes the worker pool.
    pub fn set_concurrency(&mut self, new_size: usize) {
        let current = self.concurrency.load(Ordering::SeqCst);
        if new_size > current {
            for _ in 0..(new_size - current) {
                self.spawn_worker();
            }
        } else if new_size < current {
            // Send termination signals to shrink the pool
            for _ in 0..(current - new_size) {
                let _ = self.sender.try_send(Message::Terminate);
            }
        }
        self.concurrency.store(new_size, Ordering::SeqCst);
    }

    /// Returns a snapshot of current pool metrics.
    pub fn metrics(&self) -> PoolMetrics {
        PoolMetrics {
            active: self.metrics.active.load(Ordering::SeqCst),
            queued: self.metrics.queued.load(Ordering::SeqCst),
            completed: self.metrics.completed.load(Ordering::SeqCst),
        }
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
    async fn test_concurrency_limit() {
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
        // Should not exceed concurrency of 2
        assert!(max_observed.load(Ordering::SeqCst) <= 2);
    }

    #[tokio::test]
    async fn test_metrics_and_resizing() {
        let mut pool = WorkerPool::new(2, 10);

        for _ in 0..5 {
            pool.submit(async { sleep(Duration::from_millis(200)).await })
                .await
                .unwrap();
        }

        // Wait for workers to pick up jobs
        sleep(Duration::from_millis(50)).await;
        let m = pool.metrics();
        assert_eq!(m.active, 2);
        assert_eq!(m.queued, 3);

        // Scale up to 4 workers
        pool.set_concurrency(4);
        // Give new workers time to start
        sleep(Duration::from_millis(100)).await;
        let m = pool.metrics();
        assert_eq!(m.active, 4, "Scaling up failed: expected 4 active workers");
        assert_eq!(m.queued, 1);

        pool.shutdown().await;
    }
}
