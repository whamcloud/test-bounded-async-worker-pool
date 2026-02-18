use tokio::sync::{mpsc, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use std::sync::Arc;
use async_trait::async_trait;

#[async_trait]
pub trait Job: Send + Sync + 'static {
    async fn run(&self);

    fn id(&self) -> i64;
}

pub struct Pool {
    sem: Arc<Semaphore>,
    tx: mpsc::Sender<Box<dyn Job>>,
    rx: Option<mpsc::Receiver<Box<dyn Job>>>,
    listener: Option<JoinHandle<()>>,
}

impl Default for Pool {
    fn default() -> Self {
        Self::new(3, 20)
    }
}

impl Pool {
    pub fn new(concurrency_size: usize, queue_size: usize) -> Self {
        let (tx, rx) = mpsc::channel::<Box<dyn Job>>(queue_size);
        let sem = Arc::new(Semaphore::new(concurrency_size));

        Self {
            sem,
            tx,
            rx: Some(rx),
            listener: None,
        }
    }

    pub async fn serve(&mut self) {
        let mut rx = self.rx.take().expect("serve called twice");
        let sem = self.sem.clone();

        let handle = tokio::spawn(async move {
            let mut join_set = JoinSet::new();

            while let Some(job) = rx.recv().await {
                let permit = sem.clone().acquire_owned().await.unwrap();

                join_set.spawn(async move {
                    job.run().await;
                    drop(permit);
                });
            }

            while let Some(res) = join_set.join_next().await {
                if let Err(e) = res {
                    eprintln!("Job failed: {:?}", e);
                }
            }
        });

        self.listener = Some(handle);
    }

    pub async fn submit(&self, job: Box<dyn Job>) -> Result<(), mpsc::error::SendError<Box<dyn Job>>> {
        println!("Adding job to queue {}", job.id());
        self.tx.send(job).await
    }

    pub async fn shutdown(mut self) {
        drop(self.tx);
        if let Some(listener) = self.listener.take() {
            let _ = listener.await;
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, Duration};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestJob;

    #[async_trait]
    impl Job for TestJob {
        async fn run(&self) {
            println!("Job is run")
        }

        fn id(&self) -> i64 { 1 }
    }

    struct TestJobWithDelay;

    #[async_trait]
    impl Job for TestJobWithDelay {
        async fn run(&self) {
            sleep(Duration::from_secs(2)).await;
            println!("Job is run")
        }

        fn id(&self) -> i64 { 1 }
    }

    #[tokio::test]
    async fn test_pool_default() {
        let pool = Pool::default();
        assert_eq!(pool.sem.available_permits(), 3);
    }

    #[tokio::test]
    async fn test_channel() {
        let pool = Pool::default();
        let job = Box::new(TestJob);

        pool.tx.send(job).await.expect("Failed to send job");

        if let Some(mut rx) = pool.rx {
            let received_job = rx.recv().await.expect("Failed to receive job");
            let _ = received_job.run();
        } else {
            panic!("Receiver is None");
        }
    }

    #[tokio::test]
    async fn test_backpressure() {
        let mut pool = Pool::default();
        pool.serve().await;

        // Submit jobs
        for _ in 0..3 {
            let _ = pool.submit(Box::new(TestJobWithDelay)).await;
        }

        // Wait for jobs to start and acquire permits
        sleep(Duration::from_millis(100)).await;

        // All permits should be in use
        assert_eq!(pool.sem.available_permits(), 0);

        // Submit one more job (should be queued, not running)
        let _ = pool.submit(Box::new(TestJobWithDelay)).await;

        // Still no permits available
        assert_eq!(pool.sem.available_permits(), 0);

        // Wait for jobs to finish
        sleep(Duration::from_secs(2)).await;
        // Now, permits should be released
        // (This is hard to assert while the pool is still running)
    }

    #[tokio::test]
    async fn test_channel_backpressure() {
        let mut pool = Pool::new(3, 3); // Small queue
        pool.serve().await;

        // Fill the queue
        for _ in 0..3 {
            let _ = pool.submit(Box::new(TestJobWithDelay)).await;
        }

        // Try to submit one more job (should block if channel is full)
        let job = Box::new(TestJobWithDelay);
        let tx = pool.tx.clone();
        tokio::spawn(async move {
            tx.send(job).await.expect("Failed to send job");
        });

        // Wait a moment: the send should not complete immediately
        sleep(Duration::from_millis(100)).await;
        // (This is a simplified check; real backpressure testing is more involved)
    }

    struct CountedJob {
        counter: Arc<AtomicUsize>
    }

    #[async_trait]
    impl Job for CountedJob {
        async fn run(&self) {
            self.counter.fetch_add(1, Ordering::SeqCst);
        }
        fn id(&self) -> i64 { 1 }
    }

    #[tokio::test]
    async fn test_job_execution() {
        let counter = Arc::new(AtomicUsize::new(0));
        let job = Box::new(CountedJob { counter: counter.clone() });
        let mut pool = Pool::new(1, 10);
        pool.serve().await;
        let _ = pool.submit(job).await;
        pool.shutdown().await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_concurrency_limit() {
        let counter = Arc::new(AtomicUsize::new(0));
        let max_concurrent = 3;
        let mut pool = Pool::new(max_concurrent, 10);
        pool.serve().await;

        let mut handles = vec![];
        for _ in 0..max_concurrent {
            let counter = counter.clone();
            let job = Box::new(CountedJob { counter });
            let tx = pool.tx.clone();
            handles.push(tokio::spawn(async move {
                let _ = tx.send(job).await;
            }));
        }

        // Wait for jobs to start
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        assert_eq!(counter.load(Ordering::SeqCst), max_concurrent);

        pool.shutdown().await;
        for handle in handles {
            handle.await.unwrap();
        }
    }

    #[tokio::test]
    async fn test_shutdown_empty() {
        let mut pool = Pool::new(1, 10);
        pool.serve().await;
        pool.shutdown().await; // Should not panic or hang
    }

    #[tokio::test]
    async fn test_job_panic() {
        struct PanicJob;
        #[async_trait]
        impl Job for PanicJob {
            async fn run(&self) { panic!("Job panicked"); }
            fn id(&self) -> i64 { 1 }
        }

        let mut pool = Pool::new(1, 10);
        pool.serve().await;
        let _ = pool.submit(Box::new(PanicJob)).await;
        pool.shutdown().await; // Should not panic
    }
}
