//! Coalesced latest-request present mailbox shared by `NativeViewportHost` callers and the
//! dedicated render thread.
//!
//! Callers never wait for GPU submission or swapchain presentation: each viewport holds at most
//! one pending present target, a newer request overwrites the pending dimensions, and the render
//! thread is woken only when a viewport transitions from idle to pending (zero queue buildup).

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

#[derive(Debug, Default)]
struct MailboxState {
    pending: HashMap<String, (u32, u32)>,
    order: Vec<String>,
    errors: HashMap<String, String>,
}

/// Per-viewport latest-request present slots plus the last asynchronous present error.
#[derive(Debug, Default)]
pub(crate) struct PresentMailbox {
    state: Mutex<MailboxState>,
}

impl PresentMailbox {
    /// Records the latest present target for `viewport_id`.
    ///
    /// Returns `Ok(true)` when the render thread must be woken (no present was pending for this
    /// viewport), `Ok(false)` when a pending request was overwritten in place, or the last
    /// asynchronous present failure so the caller can fall back (e.g. re-sync its surface).
    pub(crate) fn post(&self, viewport_id: &str, width: u32, height: u32) -> Result<bool, String> {
        let mut state = self.lock();
        if let Some(err) = state.errors.remove(viewport_id) {
            return Err(err);
        }
        if let Some(slot) = state.pending.get_mut(viewport_id) {
            *slot = (width, height);
            return Ok(false);
        }
        state
            .pending
            .insert(viewport_id.to_owned(), (width, height));
        state.order.push(viewport_id.to_owned());
        Ok(true)
    }

    /// Moves every pending present target (arrival order) into `out`, leaving the mailbox empty.
    pub(crate) fn take_all(&self, out: &mut Vec<(String, u32, u32)>) {
        let mut state = self.lock();
        let MailboxState { pending, order, .. } = &mut *state;
        for viewport_id in order.drain(..) {
            if let Some((width, height)) = pending.remove(&viewport_id) {
                out.push((viewport_id, width, height));
            }
        }
    }

    /// Stores the outcome of an asynchronous present so the next `post` can surface failures.
    pub(crate) fn report(&self, viewport_id: &str, result: Result<(), String>) {
        let mut state = self.lock();
        match result {
            Ok(()) => {
                state.errors.remove(viewport_id);
            }
            Err(err) => {
                state.errors.insert(viewport_id.to_owned(), err);
            }
        }
    }

    /// Drops any pending request and stale error for `viewport_id` (attach/detach/destroy).
    pub(crate) fn forget(&self, viewport_id: &str) {
        let mut state = self.lock();
        state.pending.remove(viewport_id);
        state.order.retain(|id| id != viewport_id);
        state.errors.remove(viewport_id);
    }

    fn lock(&self) -> MutexGuard<'_, MailboxState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::PresentMailbox;

    #[test]
    fn coalesces_to_latest_request_and_wakes_once_per_idle_viewport() {
        let mailbox = PresentMailbox::default();
        assert_eq!(mailbox.post("a", 100, 50), Ok(true));
        assert_eq!(mailbox.post("a", 200, 80), Ok(false));
        assert_eq!(mailbox.post("b", 10, 10), Ok(true));
        let mut out = Vec::new();
        mailbox.take_all(&mut out);
        assert_eq!(
            out,
            vec![("a".to_owned(), 200, 80), ("b".to_owned(), 10, 10)]
        );
        out.clear();
        mailbox.take_all(&mut out);
        assert_eq!(out, Vec::<(String, u32, u32)>::new());
        assert_eq!(mailbox.post("a", 1, 1), Ok(true));
    }

    #[test]
    fn surfaces_async_present_errors_once_and_forget_clears_state() {
        let mailbox = PresentMailbox::default();
        mailbox.report("a", Err("lost surface".to_owned()));
        assert_eq!(mailbox.post("a", 4, 4), Err("lost surface".to_owned()));
        assert_eq!(mailbox.post("a", 4, 4), Ok(true));
        mailbox.report("a", Err("lost again".to_owned()));
        mailbox.forget("a");
        let mut out = Vec::new();
        mailbox.take_all(&mut out);
        assert_eq!(out, Vec::<(String, u32, u32)>::new());
        assert_eq!(mailbox.post("a", 8, 8), Ok(true));
        mailbox.report("a", Ok(()));
        assert_eq!(mailbox.post("a", 8, 8), Ok(false));
    }
}
