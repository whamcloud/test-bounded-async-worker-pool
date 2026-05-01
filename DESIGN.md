# Design: Bounded Async Worker Pool

## Overview
The `WorkerPool` is a bounded asynchronous job processor designed to manage concurrency and memory usage in high-load scenarios. It ensures that system resources are protected by applying backpressure and limiting the number of active tasks.

## Concurrency Model
The pool utilizes a fixed number of worker tasks spawned on initialization.
- **Job Distribution**: Jobs are distributed via a bounded `tokio::sync::mpsc` channel.
- **Worker Coordination**: Since `mpsc::Receiver` is not `Clone` or `Sync`, it is wrapped in an `Arc<Mutex<_>>`. Each worker task locks the receiver only to fetch the next available job, minimizing contention duration.

## Backpressure
Backpressure is enforced by the bounded capacity of the internal channel. When the queue is full, the `submit` method pauses completion until a worker becomes available. This prevents unbounded memory growth and naturally throttles the producer.

## Graceful Shutdown
The shutdown process ensures all queued and in-flight jobs are completed before exiting:
1. The primary `Sender` is dropped, signaling the end of the job stream.
2. Workers receive `None` from the channel once it is empty and close their loops.
3. A `JoinSet` is used to await all worker tasks to ensure complete drainage.

## Metrics & Observability
The pool provides real-time visibility into its internal state via `AtomicUsize` counters.
- **Active**: Number of jobs currently being executed by workers.
- **Queued**: Number of jobs waiting in the channel.
- **Completed**: Total count of jobs successfully finished since initialization.
These metrics are exposed via the `metrics()` method, providing a `PoolMetrics` snapshot.

## Dynamic Resizing
The pool supports runtime adjustment of its concurrency limit via `set_concurrency(new_size)`.
- **Scaling Up**: Additional worker tasks are spawned immediately and begin processing the existing queue.
- **Scaling Down**: The pool sends `Terminate` signals into the job channel. The first available workers to receive these signals will exit their event loops gracefully.

## Trade-offs
- **Mutex vs. Semaphore**: A `Mutex` around the receiver was chosen for its simplicity and clear "worker-consumer" behavior. While a semaphore-based spawning approach is more elastic, fixed worker tasks with termination signals provide more predictable overhead and allow for easier metrics tracking.
- **Error Handling**: Currently, worker panics are not automatically recovered. In high-reliability prod environments, a supervisor pattern would be recommended.

## Usage
Comprehensive unit and integration tests are included. Run with:
```bash
cargo test
```
