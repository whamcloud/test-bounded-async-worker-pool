# Bounded Async Worker Pool - Design

## Overall Architecture and Concurrency Model

When designing this pool, the main goal was to allow arbitrary asynchronous tasks to run concurrently without leaking memory or overwhelming the system, all while keeping the API as transparent to the caller as possible.

This library relies entirely on Tokio's lightweight task scheduler. The pool itself is essentially a thin concurrency-limiting wrapper around `tokio::spawn`.

**The core primitive used here is a Semaphore.** When `submit()` is called, the pool doesn't hand the job off to a worker task. Instead, it waits to acquire a permit from a shared `tokio::sync::Semaphore`. Once the permit is acquired, the `Future` is spawned directly onto the runtime.

To manage the lifecycle of each job, an RAII pattern is used. Every job is assigned a `JobGuard` that tracks its specific state (`Received` -> `Queued` -> `Active` -> `Completed`/`Failed`). When the spawned task finishes or if it panics unexpectedly, the `Drop` implementation on the guard automatically handles safely releasing the permit and updating the telemetry counters. 

### Key Assumptions

*   **Runtime Context:** The library assumes it is being called from within an existing Tokio runtime. It does not create or manage its own runtime threads, relying instead on the active executor to schedule the spawned futures.

*   **Panic Handling:** While the library ensures internal state and telemetry remain consistent during a task panic (via the `JobGuard`), it assumes the consuming application has appropriate top-level panic handling or is prepared for the task-level failures that `tokio::spawn` provides.

* **Unbounded Submit** : Unbounded submit != Unbounded Queue. Otherwise we can handle boundedness using 'queued_jobs' stat.

## How Backpressure is Implemented

Backpressure in this system is completely non-blocking at the OS-thread level and relies entirely on async yielding.

Since the pool uses Tokio's built-in `Semaphore`, backpressure is simply applied via the `acquire_owned().await` call. If the pool has a capacity of 10, the 11th call to `submit()` will inherently push back on the caller: the `Future` returned by `submit()` will remain pending until a slot opens up. 

This means that if a caller attempts to dump 10,000 tasks into the pool, the submission process is forced to `.await`. This allows Tokio to pause the execution context rather than burning CPU cycles or exhausting memory, while the worker pool itself refuses to execute more than 10 jobs at a time.

## How Graceful Shutdown is Handled

Getting shutdown right without race conditions was one of the trickier parts of the design.

Graceful shutdown is handled using two main components: an `is_shutdown` flag (backed by a thread-safe `OnceLock`) and a custom `WaitGroup` primitive.

When `shutdown()` is called:
1. The `OnceLock` flag is immediately set. Any new calls to `submit()` see this flag and instantly return an `Error::PoolAlreadyShutdown`.
2. The `WaitGroup` is `.await`ed. 

The `WaitGroup` tracks in-flight jobs. Crucially, when `submit()` is called, it registers the job with the `WaitGroup` before it even checks the shutdown flag or asks for a semaphore permit. This order of operations closes the classic Time Of Check to Time Of Use race condition. If a shutdown triggers right as a job is being submitted across different threads, it is guaranteed that either (A) the job saw the shutdown flag and rejected itself, or (B) the shutdown logic saw the job registered in the `WaitGroup` and will correctly wait for it to finish.

## Trade-offs:

*   **Simplicity over Custom Schedulers:** By using `tokio::spawn` and a semaphore, the codebase surface area is remarkably small, entirely safe, and robust. Tokio handles the scheduling, which is one of its core strengths.

*   **Zero-cost abstractions:** The API takes `F: Future` directly. This allows callers to pass in opaque async blocks for heavily monomorphized, static dispatch performance. If compile times and binary bloat are a concern over raw speed, callers can optionally `Box::pin` their futures for dynamic dispatch. Boxing was not forced at the library boundary to avoid unnecessary overhead.

*   **Relaxed Telemetry Correctness:**  Stats are tracked using independent `AtomicUsize` counters wrapped in `Ordering::Relaxed`. The trade-off here is that state transitions (e.g., moving a job from Active to Completed) aren't perfectly transactional. Calling `get_stats()` at the exact nanosecond a job transitions might show a briefly inconsistent count. For a telemetry system, this slight temporal inconsistency is a perfectly acceptable trade-off for the lock-free performance it provides. To make the stat snapshot perfectly consistent, an `RwLock` or event-channel would have been required, creating unnecessary hot path contention.

## Known Limitations

1. **Scale-down blocks the caller:** While scaling the pool up (`resize(200)`) returns instantly, scaling down (`resize(10)`) is implemented by acquiring and "forgetting" semaphore permits. Because it has to wait for active jobs to finish before it can acquire those excess permits, a `resize()` call that shrinks the pool will block until the currently running jobs naturally drain down to the new capacity limit.

2. **Explicit Job Cancellation support:** Once a job acquires a permit and starts executing onto Tokio's scheduler, there is no way for the pool to forcibly cancel it. The library currently trusts that submitted futures are well-behaved.
   * *Note:* While the pool doesn't provide a built-in cancellation handle, callers can implement their own cancellation logic by wrapping the future passed to `submit()` (e.g., using `tokio::select!` with a cancellation signal before submission).



**NOTE** This document describes the final architecture and design decisions of the library. For the step-by-step development history and the underlying thought process, see the progress.md.
