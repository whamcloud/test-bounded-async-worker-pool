use once_cell::sync::OnceCell;
use std::sync::Arc;
use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

use crate::errors::Error;
struct Inner {
    semaphore: Arc<Semaphore>,
    is_shutdown: OnceCell<bool>,
}

impl Inner {
    fn new(workers: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(workers)),
            is_shutdown: OnceCell::new(),
        }
    }

    async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, AcquireError> {
        self.semaphore.clone().acquire_owned().await
    }

    fn shutdown(&self) {
        let _ = self.is_shutdown.set(true);
    }

    fn is_shutdown(&self) -> bool {
        self.is_shutdown.get().is_some()
    }
}

#[derive(Clone)]
pub struct WorkerPool {
    inner: Arc<Inner>,
}

impl WorkerPool {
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
    async fn submit<F>(&self, job: F) -> Result<(), Error>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if self.inner.is_shutdown() {
            return Err(Error::PoolAlreadyShutdown);
        }
        let permits = self.inner.acquire_permit().await?;

        tokio::spawn(async move {
            let _permits = permits;
            job.await;
        });
        Ok(())
    }

    async fn shutdown(&self) {
        self.inner.shutdown();

        //TODO: wait for inflight jobs
    }
}

#[cfg(test)]
mod test {

    use tokio::{join, sync::oneshot};

    use super::*;

    #[tokio::test]
    async fn test_submit() {
        let pool = WorkerPool::new(1);
        let (tx, rx) = oneshot::channel();
        let job = async {
            println!("Hello, world 1! This is job 1");
            let _ = tx.send(true);
        };
        let _ = pool.submit(job).await;

        let (tx1, rx1) = oneshot::channel();
        let job = Box::pin(async {
            println!("Hello, world! This is job 2");
            let _ = tx1.send(false);
        });
        let _ = pool.submit(job).await;
        let (first, second) = join!(rx, rx1);

        let _ = pool.shutdown().await;

        assert!(first.is_ok());
        assert!(second.is_ok());
        assert!(first.unwrap(), "expecting true from first job");
        assert!(!second.unwrap(), "expecting false from second job");

        let job = Box::pin(async { println!("Hello, world! This job will be rejected") });
        let err = pool.submit(job).await.unwrap_err();
        assert_eq!(err, Error::PoolAlreadyShutdown)
    }
}
