use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

pub mod resizable;
pub mod test_utils;

/// Common trait for worker pool submission
pub trait PoolSubmit {
    fn submit(
        &self,
        job: impl Future<Output = ()> + Send + 'static,
    ) -> impl Future<Output = Result<(), SubmitError>> + Send;
}

/// A bounded async worker pool. At most `max_workers` jobs run concurrently.
/// Submitting when the pool is full will await until a slot opens up.
///
/// # Example
/// ```no_run
/// use bounded_worker_pool::WorkerPool;
///
/// #[tokio::main]
/// async fn main() {
///     let pool = WorkerPool::new(4);
///     pool.submit(async { println!("hello from worker"); }).await.unwrap();
///     pool.shutdown().await;
/// }
/// ```
pub struct WorkerPool {
    sender: mpsc::Sender<Job>,
    semaphore: Arc<Semaphore>,
    worker_handle: Option<JoinHandle<()>>,
    max_workers: usize,
}

type Job = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

impl std::fmt::Debug for WorkerPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerPool")
            .field("max_workers", &self.max_workers)
            .field("available_permits", &self.semaphore.available_permits())
            .finish()
    }
}

impl WorkerPool {
    /// Create a new pool limited to `max_workers` concurrent jobs.
    ///
    /// # Panics
    /// Panics if `max_workers` is 0.
    pub fn new(max_workers: usize) -> Self {
        assert!(max_workers > 0, "max_workers must be greater than 0");

        // Channel capacity is max_workers - 1 because the dispatcher holds 1 job
        // while waiting for a permit. Total buffering: max_workers executing +
        // (max_workers - 1) in channel + 1 in dispatcher = 2*max_workers jobs.
        // Without the -1, we'd get 2*max_workers + 1 buffering.
        let channel_capacity = if max_workers > 1 { max_workers - 1 } else { 1 };
        let (sender, receiver) = mpsc::channel(channel_capacity);
        let semaphore = Arc::new(Semaphore::new(max_workers));

        let worker_handle = Self::spawn_dispatcher(receiver, Arc::clone(&semaphore));

        Self {
            sender,
            semaphore,
            worker_handle: Some(worker_handle),
            max_workers,
        }
    }

    /// Queue a job for execution. Awaits if all workers are currently busy.
    ///
    /// # Errors
    /// Returns `SubmitError::PoolShutdown` if `shutdown()` has been called.
    pub async fn submit<F>(&self, job: F) -> Result<(), SubmitError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.sender
            .send(Box::pin(job))
            .await
            .map_err(|_| SubmitError::PoolShutdown)
    }

    /// Shut down the pool gracefully. Stops accepting new jobs and waits for
    /// all in-flight work to complete before returning.
    pub async fn shutdown(mut self) {
        // closing the sender signals the dispatcher that no more jobs are coming
        drop(self.sender);

        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.await;
        }
    }

    /// How many worker slots are currently free.
    pub fn available_workers(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// The maximum number of concurrent workers this pool allows.
    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    fn spawn_dispatcher(
        mut receiver: mpsc::Receiver<Job>,
        semaphore: Arc<Semaphore>,
    ) -> JoinHandle<()> {
        // capture max_permits now while all permits are still free
        let max_permits = semaphore.available_permits();

        tokio::spawn(async move {
            while let Some(job) = receiver.recv().await {
                // acquire before spawning so we never exceed the concurrency limit.
                // this will await if all permits are taken.
                let permit = semaphore.clone().acquire_owned().await.unwrap();

                tokio::spawn(async move {
                    job.await;
                    // explicit drop to make slot available
                    drop(permit);
                });
            }

            // channel is drained and closed - wait for all spawned tasks to finish
            // by acquiring every permit. can't use available_permits() here because
            // in-flight jobs hold permits and won't show as available.
            let _drain = semaphore.acquire_many(max_permits as u32).await.unwrap();
        })
    }
}

impl PoolSubmit for WorkerPool {
    fn submit(
        &self,
        job: impl Future<Output = ()> + Send + 'static,
    ) -> impl Future<Output = Result<(), SubmitError>> + Send {
        self.submit(job)
    }
}

/// Returned by `submit()` when the pool has been shut down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    PoolShutdown,
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubmitError::PoolShutdown => write!(f, "Worker pool has been shut down"),
        }
    }
}

impl std::error::Error for SubmitError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_available_workers_tracking() {
        let pool = WorkerPool::new(3);
        assert_eq!(pool.available_workers(), 3);

        pool.submit(async { sleep(Duration::from_secs(1)).await })
            .await
            .unwrap();

        // give the dispatcher a moment to pick it up
        sleep(Duration::from_millis(10)).await;
        assert!(pool.available_workers() < 3);

        pool.shutdown().await;
    }
}
