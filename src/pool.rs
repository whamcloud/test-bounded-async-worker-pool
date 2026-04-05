use once_cell::sync::OnceCell;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    JobGuard,
    errors::Error,
    stats::{Stats, WorkerPoolStats},
    wait_group::{WaitGroup, WaitGuard},
};
/// Shared internal state for the worker pool.
struct Inner {
    semaphore: Arc<Semaphore>,
    is_shutdown: OnceCell<bool>,
    wait_group: WaitGroup,
    stats: Arc<Stats>,
}

impl Inner {
    fn new(workers: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(workers)),
            is_shutdown: OnceCell::new(),
            wait_group: WaitGroup::new(),
            stats: Arc::new(Stats::default()),
        }
    }

    async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, Error> {
        let permits = self.semaphore.clone().acquire_owned().await?;
        Ok(permits)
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

    fn get_stats(&self) -> Arc<Stats> {
        self.stats.clone()
    }

    /// Safely reserves a slot for a new job, handling capacity limits and tracking state.
    async fn acquire_job_slot(&self) -> Result<JobGuard, Error> {
        // Register work FIRST. This guarantees that if a concurrent shutdown occurs,
        // it will reliably see this job in the WaitGroup and wait for it.
        let wait_guard = self.add_work();

        let mut job = JobGuard::new(self.get_stats());
        job.set_wait_guard(wait_guard);

        // Check shutdown strictly AFTER adding work to prevent a race condition
        // where a shutdown sneaks in right between checking and registering.
        if self.is_shutdown() {
            return Err(Error::PoolAlreadyShutdown);
        }

        let permit = self.acquire_permit().await?;
        job.set_permit(permit);

        Ok(job)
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
    /// Enqueues a job for execution, blocking if the pool is at capacity.
    ///
    /// This method takes an opaque `Future`, leaving the choice of static vs dynamic
    /// dispatch entirely up to the consumer. Passing a raw `async move {}` block gives you
    /// highly-optimized static dispatch, while passing `Box::pin(async move {})`
    /// allows for dynamic dispatch if you want to avoid heavily monomorphized binaries.
    pub async fn submit<F>(&self, job: F) -> Result<(), Error>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let job_guard = self.inner.acquire_job_slot().await?;

        tokio::spawn(async move {
            job.await;
            drop(job_guard);
        });
        Ok(())
    }

    /// Triggers pool shutdown.
    /// Rejects new jobs and waits for active ones to finish.
    pub async fn shutdown(&self) {
        self.inner.shutdown();

        self.inner.wait().await
    }

    /// Returns a snapshot of the current pool stats.
    pub fn get_stats(&self) -> WorkerPoolStats {
        self.inner.get_stats().into()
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
        assert_eq!(err, Error::PoolAlreadyShutdown);

        let stats = pool.get_stats();
        assert_eq!(stats.completed_jobs, 2);
        assert_eq!(stats.rejected_jobs, 1);
        assert_eq!(stats.active_job, 0);
        assert_eq!(stats.queued_jobs, 0);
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

        let stats = pool.get_stats();
        assert_eq!(stats.completed_jobs, 10_000);
        assert_eq!(stats.active_job, 0);
        assert_eq!(stats.queued_jobs, 0);
        assert_eq!(stats.rejected_jobs, 0);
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

        let stats = pool.get_stats();
        assert_eq!(stats.completed_jobs, 10_000);
        assert_eq!(stats.active_job, 0);
        assert_eq!(stats.queued_jobs, 0);
        assert_eq!(stats.rejected_jobs, 0);
    }

    #[tokio::test]
    async fn test_verify_all_stats() {
        let pool = WorkerPool::new(1);
        let notify = Arc::new(tokio::sync::Notify::new());
        let notify_clone = notify.clone();

        // 1. Submit Job 1 (Consumes the only active permit)
        pool.submit(async move {
            notify_clone.notified().await;
        })
        .await
        .unwrap();

        let stats = pool.get_stats();
        assert_eq!(stats.active_job, 1);
        assert_eq!(stats.queued_jobs, 0);

        // 2. Submit Job 2 (Blocks on acquire_permit, goes into Queued state)
        let pool_clone = pool.clone();
        tokio::spawn(async move {
            pool_clone.submit(async {}).await.unwrap();
        });

        // Yield execution so tokio starts the spawned task
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let stats = pool.get_stats();
        assert_eq!(stats.active_job, 1);
        assert_eq!(stats.queued_jobs, 1);
        assert_eq!(stats.completed_jobs, 0);

        // 3. Initiate Shutdown (Spawns so it doesn't block test execution)
        let pool_shutdown = pool.clone();
        let shutdown_handle = tokio::spawn(async move {
            pool_shutdown.shutdown().await;
        });

        // Yield to allow shutdown to set the internal `is_shutdown` flag
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // 4. Submit Job 3 (Instantly rejected because pool is shut down)
        let err = pool.submit(async {}).await.unwrap_err();
        assert_eq!(err, Error::PoolAlreadyShutdown);

        let stats = pool.get_stats();
        // Active and Queued still running, Rejected increments instantly
        assert_eq!(stats.active_job, 1);
        assert_eq!(stats.queued_jobs, 1);
        assert_eq!(stats.rejected_jobs, 1);
        assert_eq!(stats.completed_jobs, 0);

        // 5. Unblock Job 1, allowing Job 2 to follow and complete, and shutdown to finish
        notify.notify_one();

        shutdown_handle.await.unwrap();

        // Everything safely completed and tracked
        let stats = pool.get_stats();
        assert_eq!(stats.active_job, 0);
        assert_eq!(stats.queued_jobs, 0);
        assert_eq!(stats.completed_jobs, 2);
        assert_eq!(stats.rejected_jobs, 1);
    }
}
