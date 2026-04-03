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


