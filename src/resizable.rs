use crate::PoolSubmit;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{RwLock, Semaphore, mpsc};
use tokio::task::JoinHandle;

/// Extended pool that supports dynamic resizing and exposes basic metrics.
/// See `WorkerPool` for the simpler version without these features.
/// Example
/// ```no_run
/// use bounded_worker_pool::resizable::ResizableWorkerPool;
///
/// #[tokio::main]
/// async fn main() {
///     let pool = ResizableWorkerPool::new(4);
///     pool.submit(async { println!("hello from worker"); }).await.unwrap();
///     pool.resize(6).await.unwrap();
///     pool.shutdown().await;
/// }
/// ```
pub struct ResizableWorkerPool {
    sender: mpsc::Sender<Job>,
    semaphore: Arc<Semaphore>,
    worker_handle: Option<JoinHandle<()>>,
    max_workers: Arc<RwLock<usize>>,
    metrics: Arc<PoolMetrics>,
}

type Job = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

impl std::fmt::Debug for ResizableWorkerPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResizableWorkerPool")
            .field("metrics", &self.metrics.snapshot())
            .field("available_permits", &self.semaphore.available_permits())
            .finish()
    }
}

/// Counters updated atomically as jobs move through the pool.
#[derive(Debug, Default)]
pub struct PoolMetrics {
    pub submitted: AtomicUsize,
    pub completed: AtomicUsize,
    pub active: AtomicUsize,
    pub queued: AtomicUsize,
}

impl PoolMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            submitted: self.submitted.load(Ordering::Relaxed),
            completed: self.completed.load(Ordering::Relaxed),
            active: self.active.load(Ordering::Relaxed),
            queued: self.queued.load(Ordering::Relaxed),
        }
    }
}

/// Point-in-time copy of pool counters.
#[derive(Debug, Clone, Copy)]
pub struct MetricsSnapshot {
    pub submitted: usize,
    pub completed: usize,
    pub active: usize,
    pub queued: usize,
}

impl std::fmt::Display for MetricsSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Submitted={} Active={} Queued={} Completed={}",
            self.submitted, self.active, self.queued, self.completed
        )
    }
}

impl ResizableWorkerPool {
    /// Create a pool with `max_workers` concurrency limit and metrics enabled.
    ///
    /// # Panics
    /// Panics if `max_workers` is 0.
    pub fn new(max_workers: usize) -> Self {
        assert!(max_workers > 0, "max_workers must be greater than 0");

        let (sender, receiver) = mpsc::channel(max_workers * 2);
        let semaphore = Arc::new(Semaphore::new(max_workers));
        let max_workers_lock = Arc::new(RwLock::new(max_workers));
        let metrics = Arc::new(PoolMetrics::new());

        let worker_handle = Self::spawn_dispatcher(
            receiver,
            Arc::clone(&semaphore),
            Arc::clone(&metrics),
            Arc::clone(&max_workers_lock),
        );

        Self {
            sender,
            semaphore,
            worker_handle: Some(worker_handle),
            max_workers: max_workers_lock,
            metrics,
        }
    }

    /// Queue a job. Awaits if all workers are busy (backpressure).
    ///
    /// # Errors
    /// Returns `SubmitError::PoolShutdown` if the pool has been shut down.
    pub async fn submit<F>(&self, job: F) -> Result<(), super::SubmitError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.metrics.submitted.fetch_add(1, Ordering::Relaxed);
        self.metrics.queued.fetch_add(1, Ordering::Relaxed);

        let metrics = Arc::clone(&self.metrics);
        let wrapped = async move {
            metrics.queued.fetch_sub(1, Ordering::Relaxed);
            metrics.active.fetch_add(1, Ordering::Relaxed);
            job.await;
            metrics.active.fetch_sub(1, Ordering::Relaxed);
            metrics.completed.fetch_add(1, Ordering::Relaxed);
        };

        self.sender
            .send(Box::pin(wrapped))
            .await
            .map_err(|_| super::SubmitError::PoolShutdown)
    }

    /// Change the concurrency limit at runtime.
    ///
    /// Growing is instant. Shrinking waits for enough in-flight jobs to
    /// finish so the permit count can be reduced cleanly - it does not
    /// cancel any work.
    ///
    /// # Errors
    /// Returns `ResizeError::InvalidSize` if `new_size` is 0.
    ///
    /// # Panics
    /// Panics if the internal semaphore has been closed (should never happen).
    pub async fn resize(&self, new_size: usize) -> Result<(), ResizeError> {
        if new_size == 0 {
            return Err(ResizeError::InvalidSize);
        }

        let mut current = self.max_workers.write().await;
        let old_size = *current;

        if new_size > old_size {
            self.semaphore.add_permits(new_size - old_size);
        } else if new_size < old_size {
            let to_remove = old_size - new_size;
            // we have to wait for enough permits to come back before we can
            // permanently remove them - try_acquire would silently skip busy ones
            let permits = self
                .semaphore
                .clone()
                .acquire_many_owned(to_remove as u32)
                .await
                .unwrap();
            permits.forget();
        }

        *current = new_size;
        Ok(())
    }

    /// Snapshot of current counters. Safe to call while jobs are running.
    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    pub async fn max_workers(&self) -> usize {
        *self.max_workers.read().await
    }

    /// Graceful shutdown. Returns final metrics after all jobs have finished.
    pub async fn shutdown(mut self) -> MetricsSnapshot {
        drop(self.sender);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.await;
        }
        self.metrics.snapshot()
    }

    fn spawn_dispatcher(
        mut receiver: mpsc::Receiver<Job>,
        semaphore: Arc<Semaphore>,
        _metrics: Arc<PoolMetrics>,
        max_workers: Arc<RwLock<usize>>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(job) = receiver.recv().await {
                let permit = semaphore.clone().acquire_owned().await.unwrap();
                tokio::spawn(async move {
                    job.await;
                    drop(permit);
                });
            }

            // same trick as WorkerPool - acquire all permits to confirm
            // every spawned task has finished before we return
            let max = *max_workers.read().await;
            let _all_permits = semaphore.acquire_many(max as u32).await.unwrap();
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeError {
    InvalidSize,
}

impl std::fmt::Display for ResizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResizeError::InvalidSize => write!(f, "Pool size must be greater than 0"),
        }
    }
}

impl std::error::Error for ResizeError {}

impl PoolSubmit for ResizableWorkerPool {
    fn submit(
        &self,
        job: impl Future<Output = ()> + Send + 'static,
    ) -> impl Future<Output = Result<(), super::SubmitError>> + Send {
        self.submit(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_basic_metrics_tracking() {
        let pool = ResizableWorkerPool::new(4);

        for _ in 0..10 {
            pool.submit(async { sleep(Duration::from_millis(10)).await })
                .await
                .unwrap();
        }
        let m = pool.metrics();
        assert_eq!(m.submitted, 10);

        let m = pool.shutdown().await;
        assert_eq!(m.submitted, 10);
        assert_eq!(m.completed, 10);
        assert_eq!(m.active, 0);
        assert_eq!(m.queued, 0);
    }

    #[tokio::test]
    async fn test_resize_changes_capacity() {
        let cases = [(2, 5), (5, 2)];
        for (workers, new_size) in cases {
            let pool = ResizableWorkerPool::new(workers);
            assert_eq!(pool.max_workers().await, workers);

            pool.resize(new_size).await.unwrap();
            assert_eq!(pool.max_workers().await, new_size);

            pool.shutdown().await;
        }
    }

    #[tokio::test]
    async fn test_resize_zero_rejected() {
        let pool = ResizableWorkerPool::new(2);
        assert_eq!(pool.resize(0).await, Err(ResizeError::InvalidSize));
        pool.shutdown().await;
    }
}
