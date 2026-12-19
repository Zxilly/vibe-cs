use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct ProcessCancellation {
    cancelled: watch::Sender<bool>,
}

impl Default for ProcessCancellation {
    fn default() -> Self {
        let (cancelled, _receiver) = watch::channel(false);
        Self { cancelled }
    }
}

impl ProcessCancellation {
    pub fn cancel(&self) {
        self.cancelled.send_replace(true);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    /// Waits until cancellation is requested.
    pub async fn cancelled(&self) {
        let mut receiver = self.cancelled.subscribe();
        loop {
            if *receiver.borrow_and_update() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_state_reaches_registered_and_late_waiters() {
        let cancellation = ProcessCancellation::default();
        let registered = cancellation.clone();
        let waiter = tokio::spawn(async move { registered.cancelled().await });
        tokio::task::yield_now().await;
        cancellation.cancel();
        let late = cancellation.clone();
        let late_waiter = tokio::spawn(async move { late.cancelled().await });

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            waiter.await.expect("registered waiter");
            late_waiter.await.expect("late waiter");
        })
        .await
        .expect("cancellation waiters must not lose the state change");
    }
}
