use worker_pool::{Pool, Job};
use async_trait::async_trait;
use tokio::time::{sleep, Duration};
use rand::RngExt;

struct MyJob {
    pub id: i64,
    duration: u64,
}

#[async_trait]
impl Job for MyJob {
    async fn run(&self) {
        println!("Running job {}", self.id);
        println!("Sleeping for {} seconds", self.duration);
        sleep(Duration::from_secs(self.duration)).await;
        println!("Finished job {}", self.id);
    }

    fn id(&self) -> i64 {
        self.id
    }
}

#[tokio::main]
async fn main() {
    let mut pool = Pool::default();
    let mut rng = rand::rng();

    for id in 1..=15 {
        let duration = rng.random_range(1..=5);
        let j = MyJob { id, duration };
        let _ = pool.submit(Box::new(j)).await;
    }

    tokio::select! {
        _ = pool.serve() => {},
        _ = tokio::signal::ctrl_c() => {},
    }

    pool.shutdown().await;
}
