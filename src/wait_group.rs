use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

/// Shared state tracking the active worker count.
/// Notifies waiters when the count hits zero.
struct WaitGroupInner {
    count: AtomicUsize,
    notify: Notify,
}

impl WaitGroupInner {
    fn add(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    fn release(&self) {
        let prev_count = self.count.fetch_sub(1, Ordering::SeqCst);
        if prev_count == 1 {
            // Wake all registered waiters simultaneously.
            self.notify.notify_waiters();
        }
    }

    /// Suspends execution until the active worker count drops entirely to 0.
    async fn wait(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);

        // Register as a waiter before reading the count to avoid a race,
        // where the last task drops between creating the future and awaiting it.
        notified.as_mut().enable();

        if self.count.load(Ordering::SeqCst) == 0 {
            return;
        }

        notified.await;
    }
}

/// A synchronization primitive to wait for a collection of concurrent tasks to finish.
#[derive(Clone)]
pub(crate) struct WaitGroup {
    inner: Arc<WaitGroupInner>,
}

/// RAII guard representing an active task.
/// The task is considered complete when this guard is dropped.
pub(crate) struct WaitGuard {
    inner: Arc<WaitGroupInner>,
}

impl WaitGroup {
    /// Creates a new, empty WaitGroup.
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(WaitGroupInner {
                count: AtomicUsize::new(0),
                notify: Notify::new(),
            }),
        }
    }

    /// Registers a new active task and returns a guard to track its completion.
    pub(crate) fn add_work(&self) -> WaitGuard {
        self.inner.add();
        WaitGuard {
            inner: self.inner.clone(),
        }
    }

    /// Pauses execution until all registered tasks are done.
    pub(crate) async fn wait(&self) {
        self.inner.wait().await;
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        self.inner.release()
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::time::Duration;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_wait_group_basic() {
        let wg = WaitGroup::new();

        let guard = wg.add_work();
        assert_eq!(wg.inner.count.load(Ordering::SeqCst), 1);

        drop(guard);
        assert_eq!(wg.inner.count.load(Ordering::SeqCst), 0);

        // This should return instantly without blocking
        wg.wait().await;
    }

    #[tokio::test]
    async fn test_wait_group_concurrent() {
        let wg = WaitGroup::new();
        let guard = wg.add_work();

        let task = tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            drop(guard);
        });

        // This will block until the spawned task drops the guard
        wg.wait().await;

        // If we reach here, the Notify correctly woke us up
        task.await.unwrap();
    }

    #[tokio::test]
    async fn test_wait_group_multiple() {
        let wg = WaitGroup::new();
        let guard1 = wg.add_work();
        let guard2 = wg.add_work();

        assert_eq!(wg.inner.count.load(Ordering::SeqCst), 2);

        tokio::spawn(async move {
            sleep(Duration::from_millis(20)).await;
            drop(guard1);
        });

        tokio::spawn(async move {
            sleep(Duration::from_millis(50)).await;
            drop(guard2);
        });

        // Should accurately wait for BOTH guards to drop
        wg.wait().await;

        assert_eq!(wg.inner.count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_wait_group_scale() {
        let wg = WaitGroup::new();

        // Spawn 10,000 highly-interleaved concurrent worker guards
        for _ in 0..10_000 {
            let guard = wg.add_work();
            tokio::spawn(async move {
                // Explicitly yield back to the Tokio scheduler to maximize
                // the chances of triggering a race condition if one existed.
                tokio::task::yield_now().await;
                drop(guard);
            });
        }

        // Must accurately wait for all 10,000 tasks to finish dropping
        wg.wait().await;

        // Counter must logically hit 0.
        assert_eq!(wg.inner.count.load(Ordering::SeqCst), 0);
    }
}
