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
