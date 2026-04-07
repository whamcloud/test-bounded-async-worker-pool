# Problem Statement:
Design and implement a bounded async worker pool.

## Functional Requirements
* Accept jobs dynamically at runtime
* Process jobs asynchronously
* Allow at most **N jobs** to execute concurrently
* When the system is at capacity, new jobs must wait
* Support graceful shutdown:
  * Stop accepting new jobs
  * Allow in-flight jobs to complete

## Constraints
* Blocking calls are not allowed
* Busy waiting is forbidden
* Unbounded queues are not allowed
* Spawning unlimited tasks is not allowed
* Memory usage must remain bounded
* The worker pool must behave correctly under load

# Initial Thoughts
Async support reqd : tokio
Bounded with backpressure (At most N jobs concurrently) : Semaphore vs chan(as a queue) -> Semaphore is more intutive/simple here
Graceful shutdown(stop new and let in-flight complete) : some hint to submit API + wait_group style support.


## APIs
static dispatch vs dynamic dispatch

# Design

To clearly outline the architectural trade-offs, rationale, and concurrency strategies, the design of this Worker Pool is broken down into four distinct evolutionary implementation phases.


## Phase 1: Core Concurrency (Semaphore & Spawn) [Done]

**Goal:** Create a worker pool capable of processing jobs asynchronously with strict bounds on concurrency and memory, without blocking.

**Architecture:**
The pool's concurrency should be exclusively bounded by a `tokio::sync::Semaphore`, configured with the given number of workers. 
When the job is submitted, it should acquire a permit first, and then physically schedule the task using `tokio::spawn(async move { ... })`.

**Rationale & Trade-offs:**
*   **Exact Backpressure:**  if N jobs are active, N+1th and subsequent jobs will be suspended
*   **No Unbounded Memory:** Limited number of semaphore permits will avoid OOM issues
*   **Zero-Cost Generics:**  No unified collection to hold queued jobs, so the API will support a strictly generic `F: Future` boundary without allocating or boxing trait objects like `Pin<Box<dyn Future>>`.

**Note**: consumers can decide dynamic and static dipatch by providing job as simple future(for static dispatcg) or boxed/pinned future(for dynamic dispatch).(binary size vs runtime cost)

---

## Phase 2: Graceful Shutdown [Done]

**Goal:** Provide a `shutdown()` mechanism that completely stops accepting new incoming jobs while strictly ensuring 100% of jobs already in the system run to completion.

**Architecture:**
We will utilize a custom lock-free `WaitGroup` functionality completely decoupled from the Semaphore, alongside an atomic shutdown flag (`OnceCell<bool>`).

The implementation should strictly avoid the infamous **TOCTOU (Time of Check to Time of Use)** race condition by controlling operation ordering:
1. `submit()` should unconditionally register its existence into the WaitGroup first.
2. It should then check the shutdown condition. If closure is initiated, it should abort instantly with an error. 
3. Registring job before the flag observation guarantees `shutdown()` will catch the exact number of actively executing and natively queued jobs. 

**Rationale & Trade-offs:**
We can't close semaphore in shutdown(as shutdown signal) as it will cancel already queued jobs which are supposed to completed. By leaving the Semaphore open and using our own flag structure, we guarantee that callers who joined the wait line prior to shutdown safely acquire their permit and execute, rather than having their queued workload aggressively aborted mid way.

---

## Phase 3: Observability Metrics [Done]

**Goal:** Provide lock-free, highly atomic runtime metrics for active, queued, completed, and rejected jobs.

**Architecture:**
This should be handled by taking advantage of Rust's RAII design model.

*   Job submitted -> `Queued`
*   Job Scheduled -> `Active`
*   Job Completed -> `Completed`
*   Job Rejected -> `Rejected` (if already shutdown)
*   Job Failed -> `Failed` (if panic)
---

## Phase 4: Dynamic Resizing API

**Goal:** To support elastic workloads, the pool must actively alter its concurrent limit upwards and downward safely.

**Architecture:**
Dynamic capacity alteration is natively straightforward via adding semaphore permits or acquiring and then forgetting the semaphore permits.

*   **Upsizing:** Directly invoking `add_permits(X)` natively introduces more concurrency bandwidth instantly without tearing down structures. 
*   **Downsizing:** Handled by forcibly "stealing/shrinking" future permits manually out of the total allowance bounds once old tasks drop them, ensuring running workloads are preserved untouched but lowering the aggregate backpressure ceiling on future spawns.

## Phase 5: Add E2Es [Done]


# Assumptions:

* **Runtime** This pool will be used inside an existing tokio runtime (otherwise we can expose an API to accept runtime or create one)

* **Panic Handler** Consumer will have proper panic handler in place

* **Rust Doc** Detailed Rust doc will be added later
