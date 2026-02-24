use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use tokio::{
    sync::{mpsc, Semaphore},
    task::JoinHandle,
};

type Job = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub struct WorkerPool {
    sender: mpsc::Sender<Job>,
    workers: Vec<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

#[derive(Debug)]
pub enum SubmitError {
    ShuttingDown,
}

impl WorkerPool {
    pub fn new(worker_count: usize, queue_capacity: usize) -> Self {
        assert!(worker_count > 0);
        assert!(queue_capacity > 0);

        let (sender, receiver) = mpsc::channel::<Job>(queue_capacity);
        let shutdown = Arc::new(AtomicBool::new(false));
        let semaphore = Arc::new(Semaphore::new(worker_count));

        let mut workers = Vec::with_capacity(worker_count);
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));

        for _ in 0..worker_count {
            let shutdown = Arc::clone(&shutdown);
            let semaphore = Arc::clone(&semaphore);
            let receiver = Arc::clone(&receiver);

            let handle = tokio::spawn(async move {
                loop {
                    if shutdown.load(Ordering::Acquire) {
                        break;
                    }

                    let job = {
                        let mut rx = receiver.lock().await;
                        rx.recv().await
                    };

                    let Some(job) = job else {
                        break;
                    };

                    let permit = semaphore.acquire().await;
                    if permit.is_err() {
                        break;
                    }

                    let _permit = permit.unwrap();
                    job.await;
                }
            });

            workers.push(handle);
        }

        Self {
            sender,
            workers,
            shutdown,
        }
    }

    pub async fn submit<F>(&self, job: F) -> Result<(), SubmitError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(SubmitError::ShuttingDown);
        }

        self.sender
            .send(Box::pin(job))
            .await
            .map_err(|_| SubmitError::ShuttingDown)
    }

    pub async fn shutdown(self) {
        self.shutdown.store(true, Ordering::Release);
        drop(self.sender);

        for worker in self.workers {
            let _ = worker.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[tokio::test]
    async fn executes_all_jobs() {
        let pool = WorkerPool::new(2, 5);
        let counter = Arc::new(Mutex::new(0));

        for _ in 0..4 {
            let c = Arc::clone(&counter);
            pool.submit(async move {
                let mut lock = c.lock().await;
                *lock += 1;
            })
            .await
            .expect("submit should succeed");
        }

        pool.shutdown().await;

        assert_eq!(*counter.lock().await, 4);
    }

    #[tokio::test]
    async fn rejects_after_shutdown() {
        let pool = WorkerPool::new(1, 1);
        pool.shutdown().await;

        let result = pool.submit(async {}).await;
        assert!(matches!(result, Err(SubmitError::ShuttingDown)));
    }
}