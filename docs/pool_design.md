# Bounded Async Worker Pool - Design Document

## Overall Architecture and Concurrency Model

**Goal:** Create a worker pool capable of processing jobs asynchronously with strict bounds on concurrency and memory, without blocking.
