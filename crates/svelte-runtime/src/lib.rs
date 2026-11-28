//! Backend-agnostic fine-grained reactive runtime.
//!
//! The runtime is synchronous and thread-affine. Copied signal handles locate
//! their owning arena through a thread-local registry, while runtime clones
//! share the backend and all reactive state.
//!
//! # Generator contract
//!
//! - Create state with [`Runtime::signal`] and memoized values with
//!   [`Runtime::derived`]. Reads register the current effect or derived value;
//!   writes invalidate dependents immediately and flush at the outermost batch
//!   boundary.
//! - Use [`Runtime::effect_with`] in generated `'static` effects to receive the
//!   runtime without capturing a cloned handle. Returning `Some(cleanup)` from
//!   an effect registers a teardown that runs before every rerun and on
//!   disposal.
//! - Call [`Runtime::own_node`] for top-level DOM roots created by generated
//!   code. Roots are removed with their active [`Scope`]. Region helpers own
//!   the roots returned by their callbacks automatically.
//! - [`render_if`] creates and disposes a child scope for each mounted branch.
//! - [`render_each`] reconciles unkeyed blocks by position.
//!   [`render_keyed_each`] (also exported as [`render_each_keyed`]) reconciles
//!   by key and preserves matching scopes and DOM roots across reorder.
//! - Each callbacks receive [`EachItem<T>`], containing `Signal<T>` and
//!   `Signal<usize>` handles. Item and index reads should use `.get()` inside
//!   effects created by the callback. Reconciliation updates these signals in
//!   place. The optional fallback callback owns a child scope while the list
//!   is empty.
//!
//! Render callbacks are untracked so their setup reads do not subscribe the
//! region itself. Dynamic DOM belongs in effects created inside the callback.
//! Each item values require `Clone + PartialEq`; keyed lists additionally
//! require unique `Clone + Eq + Hash` keys.
//!
//! # lifecycle and limitations
//!
//! - Disposal is explicit and idempotent through [`Scope::dispose`],
//!   [`Effect::dispose`], region handles, or [`Runtime::dispose`]. Dropping the
//!   last runtime handle also attempts root cleanup.
//! - Stale reads panic with a descriptive message; `try_get`/`try_with` return
//!   `None`. Stale writes are ignored. Handles cannot be moved to another
//!   thread.
//! - Flushing is synchronous; this crate does not provide an async scheduler.
//!   Updating a signal recursively from its own `update` closure is rejected by
//!   the value's runtime borrow.
//! - Backend listener and stylesheet removal helpers default to no-ops for
//!   compatibility. Backends with explicitly owned closures/resources should
//!   override them.
//! - For an each region without a fallback, generated code can write
//!   `None::<fn(Scope, &Runtime<B>) -> Vec<B::Node>>` when type inference needs
//!   help.
//! - [`Runtime<MockDomBackend>::dispatch_event`] batches and flushes mock DOM
//!   events. The low-level [`MockDomBackend::dispatch`] method batches handlers
//!   but requires [`Runtime::flush`] afterwards. Mock event handlers should
//!   mutate reactive state; direct backend mutation during dispatch is not
//!   supported while the backend is borrowed.

mod backend;
mod dispatch;
mod mock;
mod render;
mod runtime;

#[cfg(test)]
mod tests;

pub use backend::DomBackend;
pub use mock::{MockDomBackend, MockEvent, MockNode, MockOperation};
pub use render::{
    EachItem, EachRegion, IfRegion, render_each, render_each_keyed, render_if, render_keyed_each,
    render_unkeyed_each,
};
pub use runtime::{
    Derived, DerivedId, Effect, EffectId, EffectResult, EffectTeardown, Runtime, RuntimeId, Scope,
    ScopeId, Signal, SignalId,
};
