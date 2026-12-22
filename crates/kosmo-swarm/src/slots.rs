use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tokio::sync::oneshot;

/// Limits how many agents work at once. An agent that waits for its own agents
/// gives its place away, and gets the next free one when it goes on.
#[derive(Clone)]
pub(crate) struct Slots(Arc<Mutex<State>>);

struct State {
    free: usize,
    /// Those who go on with something they started.
    returning: VecDeque<oneshot::Sender<Slot>>,
    waiting: VecDeque<oneshot::Sender<Slot>>,
}

/// A place; dropping it makes it free.
pub(crate) struct Slot(Slots);

impl Slots {
    pub fn new(count: usize) -> Self {
        Self(Arc::new(Mutex::new(State { free: count.max(1), returning: VecDeque::new(), waiting: VecDeque::new() })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn take(&self, returning: bool) -> Slot {
        let receiver = {
            let mut state = self.state();
            if state.free > 0 {
                state.free -= 1;
                return Slot(self.clone());
            }
            let (sender, receiver) = oneshot::channel();
            if returning {
                state.returning.push_back(sender)
            } else {
                state.waiting.push_back(sender)
            }
            receiver
        };
        match receiver.await {
            Ok(slot) => slot,
            // The sender is only dropped after it was used.
            Err(_) => unreachable!("a waiting agent was forgotten"),
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let next = {
            let mut state = self.0.state();
            let next = state.returning.pop_front().or_else(|| state.waiting.pop_front());
            if next.is_none() {
                state.free += 1;
            }
            next
        };
        if let Some(next) = next {
            // When nobody waits there any more, the place comes back and is
            // dropped here, which gives it to the one after.
            let _ = next.send(Slot(self.0.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    #[tokio::test]
    async fn places_go_to_the_right_one() {
        let slots = Slots::new(1);
        let first = slots.take(false).await;
        let mut gone = Box::pin(slots.take(false));
        let mut second = Box::pin(slots.take(false));
        let mut returning = Box::pin(slots.take(true));
        assert!((&mut gone).now_or_never().is_none());
        assert!((&mut second).now_or_never().is_none());
        assert!((&mut returning).now_or_never().is_none());
        drop(first);
        let slot = (&mut returning).now_or_never().expect("goes first");
        assert!((&mut second).now_or_never().is_none());
        drop(gone);
        drop(slot);
        drop((&mut second).now_or_never().expect("the one before is gone"));
        // Given, but not picked up.
        let held = slots.take(false).await;
        let mut late = Box::pin(slots.take(false));
        assert!((&mut late).now_or_never().is_none());
        drop(held);
        drop(late);
        assert_eq!(slots.state().free, 1);
    }
}
