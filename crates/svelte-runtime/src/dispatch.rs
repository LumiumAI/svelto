use crate::runtime::{RuntimeId, flush_state, lookup_state};
use std::cell::{Cell, RefCell};

thread_local! {
    static EVENT_DEPTH: Cell<usize> = const { Cell::new(0) };
    static PENDING_FLUSHES: RefCell<Vec<RuntimeId>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn event_depth() -> usize {
    EVENT_DEPTH.with(|depth| depth.get())
}

pub(crate) fn queue_flush(runtime: RuntimeId) {
    PENDING_FLUSHES.with(|pending| {
        let mut pending = pending.borrow_mut();
        if !pending.contains(&runtime) {
            pending.push(runtime);
        }
    });
}

fn end_event(flush: bool) {
    let depth = EVENT_DEPTH.with(|depth| {
        let next = depth.get().saturating_sub(1);
        depth.set(next);
        next
    });
    if depth != 0 || !flush {
        return;
    }
    let runtimes = PENDING_FLUSHES.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
    for runtime in runtimes {
        if let Some(state) = lookup_state(runtime) {
            flush_state(&state);
        }
    }
}

/// Ensures event nesting is balanced even when a handler unwinds.
pub(crate) struct EventGuard {
    flush: bool,
    armed: bool,
}

impl EventGuard {
    pub(crate) fn new(flush: bool) -> Self {
        EVENT_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self { flush, armed: true }
    }
}

impl Drop for EventGuard {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            end_event(self.flush);
        }
    }
}
