# Design Notes

## The Problem

I needed a way to process jobs concurrently but without letting the concurrency grow unboundedly. The two constraints that shaped everything:

1. At most N jobs run at the same time
2. If the pool is full, the caller should wait — not get an error, not have the job silently dropped

## Design Evolution

### First Attempt: Fixed Worker Threads

My initial approach was the traditional thread pool pattern — spin up N OS threads that each loop on a shared work queue:

```rust
// Didn't work well
let workers = (0..N).map(|_| {
    thread::spawn(|| {
        while let Some(job) = queue.pop() {
            job.run();
        }
    })
}).collect();
```

Problems:
- Mixing sync and async was awkward — had to use `block_on` inside workers
- Shutdown was messy — needed a shutdown flag + join on all threads
- Couldn't leverage Tokio's work-stealing scheduler

### Second Attempt: N Tokio Tasks + Shared Channel

Switched to async but kept the worker-pool structure:

```rust
// Better but still not ideal
for _ in 0..N {
    tokio::spawn(async {
        while let Some(job) = receiver.recv().await {
            job.await;
        }
    });
}
```

Problems:
- Shutdown required coordination across N tasks
- Had to use a `Barrier` or `CountDownLatch` to know when all workers finished
- Workers could starve if jobs were unevenly distributed

### Final Approach: Dispatcher + Semaphore

Realized I was overcomplicating it. The semaphore already IS the concurrency control — I don't need N long-lived worker tasks. Just spawn each job as its own task and gate it with a permit:

```rust
// Single dispatcher, spawn-per-job
while let Some(job) = receiver.recv().await {
    let permit = semaphore.acquire_owned().await.unwrap();
    tokio::spawn(async move {
        job.await;
        drop(permit);  // slot freed
    });
}
```

This clicked because:
- One dispatcher = simple shutdown logic
- Tokio handles work distribution better than I can
- Permit drop is automatic even on panic

The trade-off is a small allocation per job (the task itself), but modern allocators handle this well and Tokio tasks are lightweight (~1KB).

## Architecture

```mermaid
flowchart TD
    A[Caller] -->|submit job| B[Bounded Channel<br>capacity = N]
    B -->|recv| C[Dispatcher Task]
    C -->|acquire permit| D[Semaphore<br>N permits]
    D -->|tokio::spawn| E[Job Task]
    E -->|drop permit when done| D

    style B fill:#f0ad4e,color:#000
    style D fill:#5bc0de,color:#000
```

There are two concurrency chokepoints working together:

- The **channel** limits how many jobs can be queued at once — when it's full `submit().await` parks the caller
- The **semaphore** limits how many jobs can execute at once — the dispatcher waits here before spawning

Together they bound total memory usage to O(N) regardless of how many callers submit.

## Job Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Queued : submit().await
    Queued --> WaitingForPermit : dispatcher recv()
    WaitingForPermit --> Active : semaphore permit acquired
    Active --> [*] : job completes, permit dropped

    note right of Queued : backpressure applied here<br>if channel is full
    note right of WaitingForPermit : waits here if all<br>N workers are busy
```

## Backpressure

When all N semaphore permits are taken and the channel is full, `sender.send()` returns `Poll::Pending`. The caller's task gets parked and woken up by Tokio when a slot opens. No busy-waiting, no threads blocked.

The channel capacity is set to `max_workers - 1` (not `max_workers`) to account for a subtle buffering issue: the dispatcher pulls a job from the channel before acquiring a permit, creating a 1-job internal buffer. This ensures total buffering stays at `2 * max_workers` submissions before backpressure kicks in. See code comments for the math.

## Graceful Shutdown

```mermaid
sequenceDiagram
    participant C as Caller
    participant D as Dispatcher
    participant J as In-flight Jobs
    participant S as Semaphore

    C->>D: drop(sender) — channel closed
    D->>D: drain remaining jobs from channel
    D->>S: acquire_many(max_permits)
    J-->>S: drop permit as each job finishes
    S-->>D: all permits returned
    D-->>C: shutdown() returns
```

The key insight: capture `max_permits` at pool creation time, then acquire all of them at shutdown. This ensures we wait for all spawned tasks to finish. See code comments for the bug we hit with `available_permits()`.

## Why a semaphore instead of a fixed thread pool?

I considered spinning up N worker tasks that each loop over a channel, but that approach requires more careful shutdown logic and doesn't integrate as cleanly with Tokio's work-stealing scheduler. The semaphore + spawn-per-job approach lets Tokio schedule tasks however it wants, which is generally more efficient for async work.

The downside is a small allocation per job for the task itself. For this use case that's fine — if job granularity were extremely fine-grained (millions of tiny operations per second) I'd revisit.

## Resizable Pool

```mermaid
flowchart LR
    R[resize call] --> Q{new > old?}
    Q -->|yes - grow| A[semaphore.add_permits<br>instant]
    Q -->|no - shrink| B[acquire_many_owned<br>waits for busy workers]
    B --> C[permit.forget<br>permanently removed]

    style A fill:#5cb85c,color:#000
    style B fill:#f0ad4e,color:#000
    style C fill:#d9534f,color:#fff
```

`ResizableWorkerPool` extends the base pool with two extra features:

**Dynamic resizing:** Growing just adds permits to the semaphore. Shrinking acquires and forgets `diff` permits — which means we wait for running jobs to finish before permanently reducing capacity. No jobs are lost either way.

**Metrics:** Each job is wrapped before being sent to the channel. The wrapper increments/decrements atomics as the job moves through queued → active → completed. We use `Relaxed` ordering since the counters are informational and don't need to synchronize other memory.

### Why Two Separate Pools?

I initially had just one pool with optional metrics (using `Option<Arc<Metrics>>`). But:
- Most users don't need metrics or resize
- The wrapping adds overhead on every job submission
- The API got cluttered with methods people didn't care about

Splitting them keeps the simple case simple. If you need metrics, opt into `ResizableWorkerPool`. If not, use `WorkerPool` and avoid the overhead.

## Trade-offs

**Simplicity vs features:** The base `WorkerPool` has no metrics and no resize. I kept it separate so users who don't need those things get a simpler API with less overhead.

**Resize blocks on shrink:** Calling `resize(smaller)` will wait for running jobs to free up permits before returning. This is the correct behavior — you can't remove a permit that's in use — but it means resize isn't instantaneous in the downward direction.

**Job signature is `Future<Output = ()>`:** Jobs can't return values or propagate errors through the pool. If you need results, use a channel inside the job closure. This keeps the pool simple and avoids complex generic bounds throughout the codebase.

**Panic isolation:** A panic inside a job will kill that task but the tokio runtime will log it and the permit will be dropped (Rust's drop guarantees apply even on panic). The pool keeps running.

## Known Limitations

- No way to cancel an in-flight job
- No job priorities — strictly FIFO
- No timeout support per job
- `shutdown()` consumes the pool; you can't restart it
- Decreasing pool size blocks the caller until enough workers finish
