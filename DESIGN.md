Requirements:
* Clear API like pool.submit(job).await pool.shutdown().await
* Busy waiting is forbidden
* No unbounded queues
* No spawning unlimited tasks
* Backpressure


- Based on above requirements, we don't need to spawn tasks and hold a threadpool waiting for jobs
- Jobs can be spawns reactively using channels
- Define a trait which can be used by clients to define their jobs and implenet the trait
- Use semaphore to limit concurrent jobs
- Implement graceful shutdown by finishing all jobs before dropping the queue

Architecture

1) Abstraction

Clients define jobs via a trait:
```
#[async_trait]
pub trait Job: Send + Sync + 'static {
    async fn run(&self);
    fn id(&self) -> i64;
}
```

2) Submission Model

Bounded Channel by using mpsc

```
mpsc::channel(queue_size)
```

3) Concurrency Control

Concurrency is enforced with:

```
Arc<Semaphore>
```
- Each job must acquire a permit before execution:
- The permit is dropped when the job finishes.

4) Reactive Execution Model

Background listener spawns jobs avoids busy work, no idle threads

5) Backpressure Model

Backpressure happens at two levels:

- queue level, when queue is full submit() awaits
- concurrency level, if all permits are used listener waits on semaphore, jobs remain queued
- this ensures, stable memory usage and concurrency



Limitations:

- Currently we only have one queue and channel
- No priority queue or priority permits implemented
- Shutdown is graceful only, no force cancel or kill switch

