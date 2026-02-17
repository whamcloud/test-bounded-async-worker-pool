use tokio::sync::{mpsc, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use std::sync::Arc;
use async_trait::async_trait;

#[async_trait]
pub trait Job: Send + Sync + 'static {
    async fn run(&self);
}

pub struct Pool {
    sem: Arc<Semaphore>,
    tx: mpsc::Sender<Box<dyn Job>>,
    rx: Option<mpsc::Receiver<Box<dyn Job>>>,
    listener: Option<JoinHandle<()>>,
}

impl Default for Pool {
    fn default() -> Self {
        Self::new()
    }
}

impl Pool {
    pub fn new() -> Self {
        let size = 3;
        let (tx, rx) = mpsc::channel::<Box<dyn Job>>(100);
        let sem = Arc::new(Semaphore::new(size));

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

    pub async fn submit(&self, job: Box<dyn Job>) {
        println!("Adding job to queue");
        self.tx.send(job).await.unwrap();
    }

    pub async fn shutdown(mut self) {
        drop(self.tx);
        if let Some(listener) = self.listener.take() {
            let _ = listener.await;
        }
    }
}
