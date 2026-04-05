use once_cell::sync::OnceCell;
use std::sync::Arc;
use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

use crate::{
    errors::Error,
    wait_group::{WaitGroup, WaitGuard},
};
/// Shared internal state for the worker pool.
struct Inner {
    semaphore: Arc<Semaphore>,
    is_shutdown: OnceCell<bool>,
    wait_group: WaitGroup,
}

impl Inner {
    fn new(workers: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(workers)),
            is_shutdown: OnceCell::new(),
            wait_group: WaitGroup::new(),
        }
    }

    async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, AcquireError> {
        self.semaphore.clone().acquire_owned().await
    }

    fn add_work(&self) -> WaitGuard {
        self.wait_group.add_work()
    }

    async fn wait(&self) {
        self.wait_group.wait().await
    }

    fn shutdown(&self) {
        let _ = self.is_shutdown.set(true);
    }

    fn is_shutdown(&self) -> bool {
        self.is_shutdown.get().is_some()
    }
}

/// A concurrency-bounded async worker pool.
/// Ensures active tasks do not exceed a fixed limit.
#[derive(Clone)]
pub struct WorkerPool {
    inner: Arc<Inner>,
}

impl WorkerPool {
    /// Creates a new pool with the given capacity.
    pub fn new(workers: usize) -> Self {
        let mut permits = workers;
        if workers == 0 {
            permits = 10; // default
        }

        Self {
            inner: Arc::new(Inner::new(permits)),
        }
    }
}

impl WorkerPool {
    /// Enqueues a job for execution.
    /// Blocks if the pool is at capacity.
    pub async fn submit<F>(&self, job: F) -> Result<(), Error>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let wait_guard = self.inner.add_work();
        if self.inner.is_shutdown() {
            return Err(Error::PoolAlreadyShutdown);
        }
        let permits = self.inner.acquire_permit().await?;

        tokio::spawn(async move {
            let _permits = permits;
            let _guard = wait_guard;
            job.await;
        });
        Ok(())
    }

    /// Triggers pool shutdown.
    /// Rejects new jobs and waits for active ones to finish.
    pub async fn shutdown(&self) {
        self.inner.shutdown();

        self.inner.wait().await
    }
}

#[cfg(test)]
mod test {

    use std::sync::Mutex;

    use super::*;

    #[tokio::test]
    async fn test_submit() {
        let pool = WorkerPool::new(1);

        // counter to mutate in jobs
        let counter = Arc::new(Mutex::new(0));
        let first = counter.clone();
        let second = counter.clone();

        // add 1 to counter
        let job = async move {
            if let Ok(mut val) = first.lock() {
                *val = *val + 1;
            }
            println!("Hello, world 1! This is job 1");
        };
        let _ = pool.submit(job).await;

        // add 1 to counter
        let job = Box::pin(async move {
            if let Ok(mut val) = second.lock() {
                *val = *val + 1;
            }
            println!("Hello, world! This is job 2");
        });
        let _ = pool.submit(job).await;

        let _ = pool.shutdown().await;
        // counter should have incremented twice
        assert_eq!(2, *counter.lock().unwrap());

        // submit a job after shutdown
        let job = Box::pin(async { println!("Hello, world! This job will be rejected") });
        let err = pool.submit(job).await.unwrap_err();
        assert_eq!(err, Error::PoolAlreadyShutdown)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_pool_scale() {
        let pool = WorkerPool::new(50);
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        for _ in 0..10_000 {
            let counter_clone = counter.clone();
            let job = async move {
                tokio::task::yield_now().await;
                counter_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            };
            pool.submit(job).await.unwrap();
        }

        pool.shutdown().await;

        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 10_000);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_pool_scale_concurrent_submit() {
        let pool = WorkerPool::new(5000);
        let executed_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // WaitGroup to track the background submit tasks
        let submit_wg = crate::wait_group::WaitGroup::new();

        for _ in 0..10 {
            let pool_clone = pool.clone();
            let executed_clone = executed_count.clone();

            let guard = submit_wg.add_work();

            tokio::spawn(async move {
                let _guard = guard;
                for _ in 0..1000 {
                    let executed_clone_inner = executed_clone.clone();
                    let job = async move {
                        tokio::task::yield_now().await;
                        executed_clone_inner.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    };

                    pool_clone.submit(job).await.unwrap();
                }
            });
        }

        // 1. Wait for all background submit tasks to finish submitting 10,000 jobs.
        submit_wg.wait().await;

        // 2. Now initiate shutdown. The internal WaitGroup uniquely blocks here until all
        // 10,000 jobs completely finish executing.
        pool.shutdown().await;

        let executed = executed_count.load(std::sync::atomic::Ordering::SeqCst);

        assert_eq!(10_000, executed);
    }
}
