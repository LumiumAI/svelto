use crate::backend::DomBackend;
use crate::dispatch;
use std::any::Any;
use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);
const MAX_EFFECT_RUNS_PER_FLUSH: usize = 100_000;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct RuntimeId(u64);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct ScopeId(usize);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct SignalId(usize);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct DerivedId(usize);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct EffectId(usize);

/// A copyable handle to an arena-backed signal.
///
/// The runtime is found through a thread-affine registry, so generated event
/// handlers do not need to carry a `Runtime<B>` solely to read or write state.
pub struct Signal<T: 'static> {
    runtime: RuntimeId,
    id: SignalId,
    generation: u64,
    marker: PhantomData<T>,
}

impl<T: 'static> Copy for Signal<T> {}
impl<T: 'static> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> fmt::Debug for Signal<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Signal")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> Hash for Signal<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.runtime.hash(state);
        self.id.hash(state);
        self.generation.hash(state);
    }
}

impl<T: 'static> PartialEq for Signal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.runtime == other.runtime && self.id == other.id && self.generation == other.generation
    }
}

impl<T: 'static> Eq for Signal<T> {}

impl<T: 'static> Signal<T> {
    pub fn runtime_id(&self) -> RuntimeId {
        self.runtime
    }

    pub fn id(&self) -> SignalId {
        self.id
    }

    pub fn is_valid(&self) -> bool {
        lookup_state(self.runtime)
            .is_some_and(|state| state.borrow().signal_is_valid(self.id, self.generation))
    }

    /// Reads and clones the value, registering the current reactive observer.
    ///
    /// # Panics
    ///
    /// Panics if the handle is stale, belongs to another thread, or its owning
    /// runtime/scope has been disposed. Use [`Signal::try_get`] for a fallible
    /// read.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.try_get().expect("stale signal handle")
    }

    pub fn try_get(&self) -> Option<T>
    where
        T: Clone,
    {
        self.try_with(T::clone)
    }

    /// Borrows the value and registers the current reactive observer.
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.try_with(f).expect("stale signal handle")
    }

    pub fn try_with<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let state = lookup_state(self.runtime)?;
        state.signal_with(self.id, self.generation, f)
    }

    /// Replaces the value and notifies dependent effects. Stale writes are
    /// ignored.
    pub fn set(&self, value: T) {
        let Some(state) = lookup_state(self.runtime) else {
            return;
        };
        if state.signal_set(self.id, self.generation, value) {
            schedule_flush(&state);
        }
    }

    /// Mutates the value in place and notifies dependent effects. Stale
    /// updates are ignored without invoking `f`.
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        let Some(state) = lookup_state(self.runtime) else {
            return;
        };
        if state.signal_update(self.id, self.generation, f) {
            schedule_flush(&state);
        }
    }
}

/// A copyable, lazily memoized derived value.
pub struct Derived<T: 'static> {
    runtime: RuntimeId,
    id: DerivedId,
    generation: u64,
    marker: PhantomData<T>,
}

impl<T: 'static> Copy for Derived<T> {}
impl<T: 'static> Clone for Derived<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> fmt::Debug for Derived<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Derived")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> Hash for Derived<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.runtime.hash(state);
        self.id.hash(state);
        self.generation.hash(state);
    }
}

impl<T: 'static> PartialEq for Derived<T> {
    fn eq(&self, other: &Self) -> bool {
        self.runtime == other.runtime && self.id == other.id && self.generation == other.generation
    }
}

impl<T: 'static> Eq for Derived<T> {}

impl<T: 'static> Derived<T> {
    pub fn runtime_id(&self) -> RuntimeId {
        self.runtime
    }

    pub fn id(&self) -> DerivedId {
        self.id
    }

    pub fn is_valid(&self) -> bool {
        lookup_state(self.runtime)
            .is_some_and(|state| state.borrow().derived_is_valid(self.id, self.generation))
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.try_get().expect("stale derived handle")
    }

    pub fn try_get(&self) -> Option<T>
    where
        T: Clone,
    {
        self.try_with(T::clone)
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.try_with(f).expect("stale derived handle")
    }

    pub fn try_with<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let state = lookup_state(self.runtime)?;
        state.derived_with(self.id, self.generation, f)
    }
}

/// A copyable effect handle. Disposal is idempotent.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct Effect {
    runtime: RuntimeId,
    id: EffectId,
    generation: u64,
}

impl Effect {
    pub fn runtime_id(&self) -> RuntimeId {
        self.runtime
    }

    pub fn id(&self) -> EffectId {
        self.id
    }

    pub fn is_valid(&self) -> bool {
        lookup_state(self.runtime)
            .is_some_and(|state| state.borrow().effect_is_valid(self.id, self.generation))
    }

    pub fn dispose(&self) {
        if let Some(state) = lookup_state(self.runtime) {
            dispose_effect(&state, self.id, self.generation);
        }
    }
}

/// A copyable scope handle. Disposing a scope also disposes its child scopes,
/// effects, signals, derived values, listeners, and stylesheets.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct Scope {
    runtime: RuntimeId,
    id: ScopeId,
    generation: u64,
}

impl Scope {
    pub fn runtime_id(&self) -> RuntimeId {
        self.runtime
    }

    pub fn id(&self) -> ScopeId {
        self.id
    }

    pub fn is_valid(&self) -> bool {
        lookup_state(self.runtime)
            .is_some_and(|state| state.borrow().scope_is_valid(self.id, self.generation))
    }

    pub fn dispose(&self) {
        if let Some(state) = lookup_state(self.runtime) {
            dispose_scope(&state, self.id, self.generation);
        }
    }

    /// Runs a closure with this scope as the owner of newly created reactive
    /// values and resources.
    pub fn run<B: DomBackend, R>(&self, rt: &Runtime<B>, f: impl FnOnce() -> R) -> R {
        rt.with_scope(*self, f)
    }
}

/// Teardown returned by an effect. It runs before every rerun and on disposal.
pub type EffectTeardown = Option<Box<dyn FnOnce()>>;

/// Conversion used by [`Runtime::effect`] so both `()` and `Some(cleanup)` are
/// accepted as effect bodies.
pub trait EffectResult {
    #[doc(hidden)]
    fn into_teardown(self) -> EffectTeardown;
}

impl EffectResult for () {
    fn into_teardown(self) -> EffectTeardown {
        None
    }
}

impl<F: FnOnce() + 'static> EffectResult for Option<F> {
    fn into_teardown(self) -> EffectTeardown {
        self.map(|cleanup| Box::new(cleanup) as Box<dyn FnOnce()>)
    }
}

/// A cloneable handle to one reactive runtime and its DOM backend.
///
/// Clones share arenas and the backend. The runtime is thread-affine; moving it
/// or its copied signal handles to another thread is intentionally unsupported.
pub struct Runtime<B: DomBackend> {
    id: RuntimeId,
    state: Rc<RefCell<ReactiveState>>,
    backend: Rc<RefCell<B>>,
    marker: PhantomData<B>,
}

impl<B: DomBackend> Clone for Runtime<B> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            state: Rc::clone(&self.state),
            backend: Rc::clone(&self.backend),
            marker: PhantomData,
        }
    }
}

impl<B: DomBackend> fmt::Debug for Runtime<B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Runtime")
            .field("id", &self.id)
            .field("disposed", &self.state.borrow().disposed)
            .finish_non_exhaustive()
    }
}

impl<B: DomBackend> Drop for Runtime<B> {
    fn drop(&mut self) {
        if Rc::strong_count(&self.state) == 1 {
            dispose_runtime(&self.state);
        }
    }
}

impl<B: DomBackend> Runtime<B> {
    pub fn new(backend: B) -> Self {
        let id = RuntimeId(NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed));
        let state = Rc::new(RefCell::new(ReactiveState::new(id)));
        register_runtime(id, Rc::downgrade(&state));
        Self {
            id,
            state,
            backend: Rc::new(RefCell::new(backend)),
            marker: PhantomData,
        }
    }

    pub fn id(&self) -> RuntimeId {
        self.id
    }

    pub fn root_scope(&self) -> Scope {
        Scope {
            runtime: self.id,
            id: ScopeId(0),
            generation: self.state.borrow().root_generation,
        }
    }

    pub fn active_scope(&self) -> Option<Scope> {
        self.state.borrow().active_scope()
    }

    pub fn signal<T: 'static>(&self, value: T) -> Signal<T> {
        self.state.new_signal(value)
    }

    pub fn derived<T: 'static, F>(&self, compute: F) -> Derived<T>
    where
        F: Fn() -> T + 'static,
    {
        self.state.new_derived(Rc::new(move || Box::new(compute())))
    }

    /// Creates and immediately runs an effect. The body may return
    /// `Some(cleanup)` to register a teardown.
    pub fn effect<F, R>(&self, effect: F) -> Effect
    where
        F: FnMut() -> R + 'static,
        R: EffectResult,
    {
        let mut effect = effect;
        self.effect_with(move |_| effect().into_teardown())
    }

    /// Effect variant whose body receives the runtime. This avoids requiring
    /// generated code to capture a cloned `Runtime` in every `'static` effect.
    pub fn effect_with<F>(&self, effect: F) -> Effect
    where
        F: FnMut(&Runtime<B>) -> EffectTeardown + 'static,
    {
        self.create_effect(effect, false)
    }

    pub(crate) fn effect_with_persistent<F>(&self, effect: F) -> Effect
    where
        F: FnMut(&Runtime<B>) -> EffectTeardown + 'static,
    {
        self.create_effect(effect, true)
    }

    fn create_effect<F>(&self, effect: F, persistent_cleanup: bool) -> Effect
    where
        F: FnMut(&Runtime<B>) -> EffectTeardown + 'static,
    {
        let function: Rc<dyn EffectFunction> = Rc::new(ClosureEffect::<B, F> {
            backend: Rc::clone(&self.backend),
            effect: RefCell::new(effect),
            marker: PhantomData,
        });
        let handle = self.state.new_effect(function, persistent_cleanup);
        run_effect(&self.state, handle.id, handle.generation);
        handle
    }

    pub fn scope(&self) -> Scope {
        self.state.new_scope()
    }

    pub fn scope_with<R>(&self, f: impl FnOnce() -> R) -> (Scope, R) {
        let scope = self.scope();
        let result = self.with_scope(scope, f);
        (scope, result)
    }

    pub fn with_scope<R>(&self, scope: Scope, f: impl FnOnce() -> R) -> R {
        if !self
            .state
            .borrow()
            .scope_is_valid(scope.id, scope.generation)
        {
            panic!("cannot enter a stale or disposed scope");
        }
        let _guard = ScopeGuard::new(Rc::clone(&self.state), scope.id);
        f()
    }

    pub fn dispose_scope(&self, scope: Scope) {
        dispose_scope(&self.state, scope.id, scope.generation);
    }

    /// Runs `f` without registering reactive reads in the enclosing effect or
    /// derived computation.
    pub fn untrack<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = ObserverGuard::new(Rc::clone(&self.state), None);
        f()
    }

    pub fn batch<R>(&self, f: impl FnOnce() -> R) -> R {
        batch_state(&self.state, f)
    }

    /// Flushes pending effects when no batch or event dispatch is active.
    pub fn flush(&self) {
        flush_state(&self.state);
    }

    /// Disposes the root scope and unregisters the runtime. Copied handles
    /// become stale; subsequent writes are ignored.
    pub fn dispose(&self) {
        dispose_runtime(&self.state);
    }

    pub fn with_backend<R>(&self, f: impl FnOnce(&mut B) -> R) -> R {
        f(&mut self.backend.borrow_mut())
    }

    /// Runs a backend event dispatcher inside the runtime's event batch.
    pub fn dispatch_with<R>(&self, dispatch: impl FnOnce(&mut B) -> R) -> R {
        let _event_guard = dispatch::EventGuard::new(true);
        self.with_backend(dispatch)
    }

    pub fn create_element(&self, tag: &str) -> B::Node {
        self.backend.borrow_mut().create_element(tag)
    }

    pub fn create_text(&self, text: &str) -> B::Node {
        self.backend.borrow_mut().create_text(text)
    }

    pub fn create_anchor(&self) -> B::Node {
        self.backend.borrow_mut().create_anchor()
    }

    pub fn create_comment(&self) -> B::Node {
        self.backend.borrow_mut().create_comment()
    }

    pub fn set_text(&self, node: B::Node, text: &str) {
        self.backend.borrow_mut().set_text(node, text);
    }

    pub fn set_attr(&self, node: B::Node, name: &str, value: &str) {
        self.backend.borrow_mut().set_attr(node, name, value);
    }

    pub fn remove_attr(&self, node: B::Node, name: &str) {
        self.backend.borrow_mut().remove_attr(node, name);
    }

    pub fn toggle_class(&self, node: B::Node, class_name: &str, active: bool) {
        self.backend
            .borrow_mut()
            .toggle_class(node, class_name, active);
    }

    pub fn append_child(&self, parent: B::Node, child: B::Node) {
        self.backend.borrow_mut().append_child(parent, child);
    }

    pub fn insert_before(&self, parent: B::Node, child: B::Node, anchor: B::Node) {
        self.backend
            .borrow_mut()
            .insert_before(parent, child, anchor);
    }

    pub fn remove_node(&self, node: B::Node) {
        self.backend.borrow_mut().remove_node(node);
    }

    /// Registers a top-level DOM root for removal when the active scope is
    /// disposed. Descendant nodes are removed by the backend's `remove_node`.
    ///
    /// Generated components should call this for roots they create themselves.
    /// Region helpers own the roots returned by their render callbacks.
    pub fn own_node(&self, node: B::Node) {
        self.state.borrow().ensure_active_scope();
        let backend = Rc::clone(&self.backend);
        self.state
            .register_scope_cleanup(Box::new(move || backend.borrow_mut().remove_node(node)));
    }

    pub fn add_event_listener(
        &self,
        node: B::Node,
        event: &str,
        mut handler: Box<dyn FnMut(B::Event)>,
    ) {
        self.state.borrow().ensure_active_scope();
        let runtime_id = self.id;
        let event_name = event.to_owned();
        let wrapped = Box::new(move |event| {
            let _event_guard = dispatch::EventGuard::new(true);
            if let Some(state) = lookup_state(runtime_id) {
                batch_state(&state, || handler(event));
            }
        });
        self.backend
            .borrow_mut()
            .add_event_listener(node, event, wrapped);

        let backend = Rc::clone(&self.backend);
        let cleanup_event = event_name.clone();
        self.state.register_cleanup(Box::new(move || {
            backend
                .borrow_mut()
                .remove_event_listener(node, &cleanup_event);
        }));
    }

    pub fn remove_event_listener(&self, node: B::Node, event: &str) {
        self.backend.borrow_mut().remove_event_listener(node, event);
    }

    pub fn inject_stylesheet(&self, id: &str, css: &str) {
        self.state.borrow().ensure_active_scope();
        self.backend.borrow_mut().inject_stylesheet(id, css);

        let backend = Rc::clone(&self.backend);
        let cleanup_id = id.to_owned();
        self.state.register_cleanup(Box::new(move || {
            backend.borrow_mut().remove_stylesheet(&cleanup_id);
        }));
    }

    pub fn remove_stylesheet(&self, id: &str) {
        self.backend.borrow_mut().remove_stylesheet(id);
    }

    pub(crate) fn backend_handle(&self) -> Rc<RefCell<B>> {
        Rc::clone(&self.backend)
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash)]
enum Source {
    Signal(SignalId),
    Derived(DerivedId),
}

#[derive(Copy, Clone, Eq, PartialEq, Hash)]
enum Observer {
    Effect(EffectId),
    Derived(DerivedId),
}

struct SignalSlot {
    generation: u64,
    active: bool,
    owner: ScopeId,
    value: Option<Rc<RefCell<Box<dyn Any>>>>,
    dependents: Vec<Observer>,
}

struct DerivedSlot {
    generation: u64,
    active: bool,
    owner: ScopeId,
    compute: Option<Rc<dyn Fn() -> Box<dyn Any>>>,
    value: Option<Rc<RefCell<Box<dyn Any>>>>,
    dirty: bool,
    computing: bool,
    dependencies: Vec<Source>,
    dependents: Vec<Observer>,
}

struct EffectSlot {
    generation: u64,
    active: bool,
    owner: ScopeId,
    function: Option<Rc<dyn EffectFunction>>,
    dependencies: Vec<Source>,
    pending: bool,
    teardown: Option<Box<dyn FnOnce()>>,
    persistent_cleanup: Option<Box<dyn FnOnce()>>,
    persistent: bool,
    run_cleanup: Vec<Box<dyn FnOnce()>>,
}

struct ScopeSlot {
    generation: u64,
    active: bool,
    disposing: bool,
    parent: Option<ScopeId>,
    children: Vec<ScopeId>,
    effects: Vec<EffectId>,
    signals: Vec<SignalId>,
    derived: Vec<DerivedId>,
    cleanup: Vec<Box<dyn FnOnce()>>,
}

pub(crate) struct ReactiveState {
    runtime: RuntimeId,
    root_generation: u64,
    scopes: Vec<ScopeSlot>,
    signals: Vec<SignalSlot>,
    derived: Vec<DerivedSlot>,
    effects: Vec<EffectSlot>,
    current_scopes: Vec<ScopeId>,
    current_effects: Vec<EffectId>,
    observers: Vec<Option<Observer>>,
    pending: Vec<EffectId>,
    batch_depth: usize,
    flushing: bool,
    disposed: bool,
}

impl ReactiveState {
    fn new(runtime: RuntimeId) -> Self {
        Self {
            runtime,
            root_generation: 0,
            scopes: vec![ScopeSlot {
                generation: 0,
                active: true,
                disposing: false,
                parent: None,
                children: Vec::new(),
                effects: Vec::new(),
                signals: Vec::new(),
                derived: Vec::new(),
                cleanup: Vec::new(),
            }],
            signals: Vec::new(),
            derived: Vec::new(),
            effects: Vec::new(),
            current_scopes: vec![ScopeId(0)],
            current_effects: Vec::new(),
            observers: Vec::new(),
            pending: Vec::new(),
            batch_depth: 0,
            flushing: false,
            disposed: false,
        }
    }

    fn ensure_active_scope(&self) {
        if self.disposed || self.active_scope().is_none() {
            panic!("cannot create reactive values or resources without an active scope");
        }
    }

    fn active_scope(&self) -> Option<Scope> {
        let id = self.current_scopes.last().copied()?;
        let slot = self.scopes.get(id.0)?;
        (slot.active && !slot.disposing).then_some(Scope {
            runtime: self.runtime,
            id,
            generation: slot.generation,
        })
    }

    fn owner(&self) -> Option<ScopeId> {
        self.active_scope().map(|scope| scope.id)
    }

    fn scope_is_valid(&self, id: ScopeId, generation: u64) -> bool {
        self.scopes.get(id.0).is_some_and(|slot| {
            slot.active && !slot.disposing && slot.generation == generation && !self.disposed
        })
    }

    fn signal_is_valid(&self, id: SignalId, generation: u64) -> bool {
        self.signals.get(id.0).is_some_and(|slot| {
            slot.active
                && slot.generation == generation
                && self.scope_is_valid(slot.owner, self.scopes[slot.owner.0].generation)
        })
    }

    fn derived_is_valid(&self, id: DerivedId, generation: u64) -> bool {
        self.derived.get(id.0).is_some_and(|slot| {
            slot.active
                && slot.generation == generation
                && self.scope_is_valid(slot.owner, self.scopes[slot.owner.0].generation)
        })
    }

    fn effect_is_valid(&self, id: EffectId, generation: u64) -> bool {
        self.effects.get(id.0).is_some_and(|slot| {
            slot.active
                && slot.generation == generation
                && self.scope_is_valid(slot.owner, self.scopes[slot.owner.0].generation)
        })
    }
}

trait ReactiveStateMethods: Sized {
    fn new_scope(&self) -> Scope;
    fn new_signal<T: 'static>(&self, value: T) -> Signal<T>;
    fn new_derived<T: 'static>(&self, compute: Rc<dyn Fn() -> Box<dyn Any>>) -> Derived<T>;
    fn new_effect(&self, function: Rc<dyn EffectFunction>, persistent: bool) -> Effect;
    fn register_cleanup(&self, cleanup: Box<dyn FnOnce()>);
    fn register_scope_cleanup(&self, cleanup: Box<dyn FnOnce()>);
    fn signal_with<T: 'static, R>(
        &self,
        id: SignalId,
        generation: u64,
        f: impl FnOnce(&T) -> R,
    ) -> Option<R>;
    fn signal_set<T: 'static>(&self, id: SignalId, generation: u64, value: T) -> bool;
    fn signal_update<T: 'static>(
        &self,
        id: SignalId,
        generation: u64,
        f: impl FnOnce(&mut T),
    ) -> bool;
    fn derived_with<T: 'static, R>(
        &self,
        id: DerivedId,
        generation: u64,
        f: impl FnOnce(&T) -> R,
    ) -> Option<R>;
}

impl ReactiveStateMethods for Rc<RefCell<ReactiveState>> {
    fn new_scope(&self) -> Scope {
        self.borrow().ensure_active_scope();
        let parent = self.borrow().owner().expect("active scope");
        let mut state = self.borrow_mut();
        let id = ScopeId(state.scopes.len());
        let generation = 0;
        state.scopes.push(ScopeSlot {
            generation,
            active: true,
            disposing: false,
            parent: Some(parent),
            children: Vec::new(),
            effects: Vec::new(),
            signals: Vec::new(),
            derived: Vec::new(),
            cleanup: Vec::new(),
        });
        state.scopes[parent.0].children.push(id);
        Scope {
            runtime: state.runtime,
            id,
            generation,
        }
    }

    fn new_signal<T: 'static>(&self, value: T) -> Signal<T> {
        self.borrow().ensure_active_scope();
        let owner = self.borrow().owner().expect("active scope");
        let mut state = self.borrow_mut();
        let id = SignalId(state.signals.len());
        state.signals.push(SignalSlot {
            generation: 0,
            active: true,
            owner,
            value: Some(Rc::new(RefCell::new(Box::new(value)))),
            dependents: Vec::new(),
        });
        state.scopes[owner.0].signals.push(id);
        Signal {
            runtime: state.runtime,
            id,
            generation: 0,
            marker: PhantomData,
        }
    }

    fn new_derived<T: 'static>(&self, compute: Rc<dyn Fn() -> Box<dyn Any>>) -> Derived<T> {
        self.borrow().ensure_active_scope();
        let owner = self.borrow().owner().expect("active scope");
        let mut state = self.borrow_mut();
        let id = DerivedId(state.derived.len());
        state.derived.push(DerivedSlot {
            generation: 0,
            active: true,
            owner,
            compute: Some(compute),
            value: None,
            dirty: true,
            computing: false,
            dependencies: Vec::new(),
            dependents: Vec::new(),
        });
        state.scopes[owner.0].derived.push(id);
        Derived {
            runtime: state.runtime,
            id,
            generation: 0,
            marker: PhantomData,
        }
    }

    fn new_effect(&self, function: Rc<dyn EffectFunction>, persistent: bool) -> Effect {
        self.borrow().ensure_active_scope();
        let owner = self.borrow().owner().expect("active scope");
        let mut state = self.borrow_mut();
        let id = EffectId(state.effects.len());
        state.effects.push(EffectSlot {
            generation: 0,
            active: true,
            owner,
            function: Some(function),
            dependencies: Vec::new(),
            pending: false,
            teardown: None,
            persistent_cleanup: None,
            persistent,
            run_cleanup: Vec::new(),
        });
        state.scopes[owner.0].effects.push(id);
        Effect {
            runtime: state.runtime,
            id,
            generation: 0,
        }
    }

    fn register_cleanup(&self, cleanup: Box<dyn FnOnce()>) {
        let (target, scope) = {
            let state = self.borrow();
            let scope = state.active_scope();
            let target = scope.and_then(|scope| {
                state.current_effects.last().copied().filter(|id| {
                    state.effects[id.0].owner == scope.id
                        && state.effect_is_valid(*id, state.effects[id.0].generation)
                })
            });
            (target, scope)
        };
        let mut state = self.borrow_mut();
        if let Some(id) = target {
            state.effects[id.0].run_cleanup.push(cleanup);
        } else if let Some(scope) = scope {
            state.scopes[scope.id.0].cleanup.push(cleanup);
        } else {
            panic!("cannot register cleanup without an active scope or effect");
        }
    }

    fn register_scope_cleanup(&self, cleanup: Box<dyn FnOnce()>) {
        let scope = self.borrow().active_scope();
        let mut state = self.borrow_mut();
        if let Some(scope) = scope {
            state.scopes[scope.id.0].cleanup.push(cleanup);
        } else {
            panic!("cannot register scope cleanup without an active scope");
        }
    }

    fn signal_with<T: 'static, R>(
        &self,
        id: SignalId,
        generation: u64,
        f: impl FnOnce(&T) -> R,
    ) -> Option<R> {
        let value = {
            let mut state = self.borrow_mut();
            if !state.signal_is_valid(id, generation) {
                return None;
            }
            state.track(Source::Signal(id));
            Rc::clone(
                state.signals[id.0]
                    .value
                    .as_ref()
                    .expect("active signal value"),
            )
        };
        let value = value.borrow();
        Some(f(value.downcast_ref::<T>().expect("signal type mismatch")))
    }

    fn signal_set<T: 'static>(&self, id: SignalId, generation: u64, value: T) -> bool {
        let slot = {
            let state = self.borrow();
            if !state.signal_is_valid(id, generation) {
                return false;
            }
            Rc::clone(
                state.signals[id.0]
                    .value
                    .as_ref()
                    .expect("active signal value"),
            )
        };
        *slot.borrow_mut() = Box::new(value);
        self.borrow_mut().invalidate(Source::Signal(id));
        true
    }

    fn signal_update<T: 'static>(
        &self,
        id: SignalId,
        generation: u64,
        f: impl FnOnce(&mut T),
    ) -> bool {
        let slot = {
            let state = self.borrow();
            if !state.signal_is_valid(id, generation) {
                return false;
            }
            Rc::clone(
                state.signals[id.0]
                    .value
                    .as_ref()
                    .expect("active signal value"),
            )
        };
        f(slot
            .borrow_mut()
            .downcast_mut::<T>()
            .expect("signal type mismatch"));
        self.borrow_mut().invalidate(Source::Signal(id));
        true
    }

    fn derived_with<T: 'static, R>(
        &self,
        id: DerivedId,
        generation: u64,
        f: impl FnOnce(&T) -> R,
    ) -> Option<R> {
        let value = {
            let mut state = self.borrow_mut();
            if !state.derived_is_valid(id, generation) {
                return None;
            }
            if !state.derived[id.0].dirty {
                Rc::clone(
                    state.derived[id.0]
                        .value
                        .as_ref()
                        .expect("clean derived value"),
                )
            } else {
                if state.derived[id.0].computing {
                    panic!("cyclic derived computation");
                }
                let compute = state.derived[id.0]
                    .compute
                    .as_ref()
                    .expect("active derived computation")
                    .clone();
                state.detach_observer(Observer::Derived(id));
                state.derived[id.0].dependencies.clear();
                state.derived[id.0].computing = true;
                drop(state);

                let _computing_guard = ComputingGuard::new(Rc::clone(self), id);
                let _observer_guard =
                    ObserverGuard::new(Rc::clone(self), Some(Observer::Derived(id)));
                let computed = compute();

                let mut state = self.borrow_mut();
                if !state.derived_is_valid(id, generation) {
                    return None;
                }
                let value = Rc::new(RefCell::new(computed));
                state.derived[id.0].value = Some(Rc::clone(&value));
                state.derived[id.0].dirty = false;
                value
            }
        };
        self.borrow_mut().track(Source::Derived(id));
        let value = value.borrow();
        Some(f(value.downcast_ref::<T>().expect("derived type mismatch")))
    }
}

impl ReactiveState {
    fn track(&mut self, source: Source) {
        let Some(Some(observer)) = self.observers.last().copied() else {
            return;
        };
        let dependencies = match observer {
            Observer::Effect(id) => &mut self.effects[id.0].dependencies,
            Observer::Derived(id) => &mut self.derived[id.0].dependencies,
        };
        if !dependencies.contains(&source) {
            dependencies.push(source);
        }
        let dependents = match source {
            Source::Signal(id) => &mut self.signals[id.0].dependents,
            Source::Derived(id) => &mut self.derived[id.0].dependents,
        };
        if !dependents.contains(&observer) {
            dependents.push(observer);
        }
    }

    fn detach_observer(&mut self, observer: Observer) {
        let dependencies = match observer {
            Observer::Effect(id) => self.effects[id.0].dependencies.clone(),
            Observer::Derived(id) => self.derived[id.0].dependencies.clone(),
        };
        for source in dependencies {
            let dependents = match source {
                Source::Signal(id) => &mut self.signals[id.0].dependents,
                Source::Derived(id) => &mut self.derived[id.0].dependents,
            };
            dependents.retain(|candidate| *candidate != observer);
        }
        match observer {
            Observer::Effect(id) => self.effects[id.0].dependencies.clear(),
            Observer::Derived(id) => self.derived[id.0].dependencies.clear(),
        }
    }

    fn invalidate(&mut self, source: Source) {
        let dependents = match source {
            Source::Signal(id) => self.signals[id.0].dependents.clone(),
            Source::Derived(id) => self.derived[id.0].dependents.clone(),
        };
        for observer in dependents {
            self.invalidate_observer(observer);
        }
    }

    fn invalidate_observer(&mut self, observer: Observer) {
        match observer {
            Observer::Effect(id) => {
                if self.effect_is_valid(id, self.effects[id.0].generation)
                    && !self.effects[id.0].pending
                {
                    self.effects[id.0].pending = true;
                    self.pending.push(id);
                }
            }
            Observer::Derived(id) => {
                if self.derived_is_valid(id, self.derived[id.0].generation)
                    && !self.derived[id.0].dirty
                {
                    self.derived[id.0].dirty = true;
                    let dependents = self.derived[id.0].dependents.clone();
                    for dependent in dependents {
                        self.invalidate_observer(dependent);
                    }
                }
            }
        }
    }

    fn next_pending(&mut self) -> Option<EffectId> {
        while let Some(id) = self.pending.pop() {
            if self.effect_is_valid(id, self.effects[id.0].generation) {
                return Some(id);
            }
        }
        None
    }
}

trait EffectFunction {
    fn run(&self, runtime: RuntimeId) -> EffectTeardown;
}

struct ClosureEffect<B: DomBackend, F> {
    backend: Rc<RefCell<B>>,
    effect: RefCell<F>,
    marker: PhantomData<B>,
}

impl<B: DomBackend, F> EffectFunction for ClosureEffect<B, F>
where
    F: FnMut(&Runtime<B>) -> EffectTeardown + 'static,
{
    fn run(&self, runtime: RuntimeId) -> EffectTeardown {
        let state = lookup_state(runtime).expect("effect runtime disappeared");
        let rt = Runtime {
            id: runtime,
            state,
            backend: Rc::clone(&self.backend),
            marker: PhantomData,
        };
        self.effect.borrow_mut()(&rt)
    }
}

fn run_effect(state: &Rc<RefCell<ReactiveState>>, id: EffectId, generation: u64) {
    let (function, owner, persistent, cleanup, teardown) = {
        let mut state = state.borrow_mut();
        if !state.effect_is_valid(id, generation) {
            return;
        }
        state.effects[id.0].pending = false;
        state.detach_observer(Observer::Effect(id));
        let cleanup = std::mem::take(&mut state.effects[id.0].run_cleanup);
        let teardown = if state.effects[id.0].persistent {
            None
        } else {
            state.effects[id.0].teardown.take()
        };
        (
            state.effects[id.0]
                .function
                .as_ref()
                .expect("active effect function")
                .clone(),
            state.effects[id.0].owner,
            state.effects[id.0].persistent,
            cleanup,
            teardown,
        )
    };

    run_cleanup(cleanup, teardown);

    let _scope_guard = ScopeGuard::new(Rc::clone(state), owner);
    let _effect_guard = CurrentEffectGuard::new(Rc::clone(state), id);
    let _observer_guard = ObserverGuard::new(Rc::clone(state), Some(Observer::Effect(id)));
    let runtime = state.borrow().runtime;
    let output = function.run(runtime);
    drop(_observer_guard);
    drop(_effect_guard);
    drop(_scope_guard);

    if !state.borrow().effect_is_valid(id, generation) {
        if let Some(cleanup) = output {
            cleanup();
        }
        return;
    }
    let mut state = state.borrow_mut();
    if persistent {
        if state.effects[id.0].persistent_cleanup.is_none() {
            state.effects[id.0].persistent_cleanup = output;
        }
    } else {
        state.effects[id.0].teardown = output;
    }
}

fn run_cleanup(resources: Vec<Box<dyn FnOnce()>>, teardown: Option<Box<dyn FnOnce()>>) {
    for cleanup in resources {
        cleanup();
    }
    if let Some(teardown) = teardown {
        teardown();
    }
}

fn dispose_effect(state: &Rc<RefCell<ReactiveState>>, id: EffectId, generation: u64) {
    let (function, resources, teardown, persistent_cleanup) = {
        let mut state = state.borrow_mut();
        let Some(slot) = state.effects.get_mut(id.0) else {
            return;
        };
        if !slot.active || slot.generation != generation {
            return;
        }
        slot.active = false;
        slot.generation = slot.generation.wrapping_add(1);
        state.pending.retain(|pending| *pending != id);
        state.detach_observer(Observer::Effect(id));
        let slot = &mut state.effects[id.0];
        (
            slot.function.take(),
            std::mem::take(&mut slot.run_cleanup),
            slot.teardown.take(),
            slot.persistent_cleanup.take(),
        )
    };
    drop(function);
    run_cleanup(resources, teardown);
    if let Some(cleanup) = persistent_cleanup {
        cleanup();
    }
}

fn dispose_scope(state: &Rc<RefCell<ReactiveState>>, id: ScopeId, generation: u64) {
    let (children, effects, signals, derived, cleanup) = {
        let mut state = state.borrow_mut();
        let Some(slot) = state.scopes.get_mut(id.0) else {
            return;
        };
        if !slot.active || slot.disposing || slot.generation != generation {
            return;
        }
        slot.disposing = true;
        let parent = slot.parent;
        if let Some(parent) = parent {
            state.scopes[parent.0].children.retain(|child| *child != id);
        }
        let slot = &mut state.scopes[id.0];
        (
            std::mem::take(&mut slot.children),
            std::mem::take(&mut slot.effects),
            std::mem::take(&mut slot.signals),
            std::mem::take(&mut slot.derived),
            std::mem::take(&mut slot.cleanup),
        )
    };

    run_cleanup(cleanup, None);
    for effect in effects {
        let generation = state.borrow().effects[effect.0].generation;
        dispose_effect(state, effect, generation);
    }
    for child in children {
        let generation = state.borrow().scopes[child.0].generation;
        dispose_scope(state, child, generation);
    }
    for derived_id in derived {
        let mut state = state.borrow_mut();
        if let Some(slot) = state.derived.get_mut(derived_id.0) {
            slot.active = false;
            slot.generation = slot.generation.wrapping_add(1);
            slot.compute = None;
            slot.value = None;
            slot.dependents.clear();
            state.detach_observer(Observer::Derived(derived_id));
        }
    }
    for signal_id in signals {
        let mut state = state.borrow_mut();
        if let Some(slot) = state.signals.get_mut(signal_id.0) {
            slot.active = false;
            slot.generation = slot.generation.wrapping_add(1);
            slot.value = None;
            slot.dependents.clear();
        }
    }
    let mut state = state.borrow_mut();
    if let Some(slot) = state.scopes.get_mut(id.0) {
        slot.active = false;
        slot.disposing = false;
        slot.generation = slot.generation.wrapping_add(1);
        if id == ScopeId(0) {
            state.root_generation = slot.generation;
        }
    }
}

fn dispose_runtime(state: &Rc<RefCell<ReactiveState>>) {
    let root = {
        let state = state.borrow();
        if state.disposed {
            return;
        }
        Scope {
            runtime: state.runtime,
            id: ScopeId(0),
            generation: state.root_generation,
        }
    };
    dispose_scope(state, root.id, root.generation);
    state.borrow_mut().disposed = true;
    unregister_runtime(root.runtime);
}

pub(crate) fn flush_state(state: &Rc<RefCell<ReactiveState>>) {
    if dispatch::event_depth() != 0 {
        return;
    }
    {
        let mut state = state.borrow_mut();
        if state.disposed || state.flushing || state.batch_depth != 0 {
            return;
        }
        state.flushing = true;
    }
    let _flush_guard = FlushingGuard::new(Rc::clone(state));
    let mut runs = 0;
    loop {
        let id = state.borrow_mut().next_pending();
        let Some(id) = id else {
            break;
        };
        let generation = state.borrow().effects[id.0].generation;
        run_effect(state, id, generation);
        runs += 1;
        if runs > MAX_EFFECT_RUNS_PER_FLUSH {
            panic!(
                "effect flush exceeded {MAX_EFFECT_RUNS_PER_FLUSH} runs; possible reactive cycle"
            );
        }
    }
}

fn schedule_flush(state: &Rc<RefCell<ReactiveState>>) {
    let ready = {
        let state = state.borrow_mut();
        !state.disposed && !state.flushing && state.batch_depth == 0
    };
    if !ready {
        return;
    }
    if dispatch::event_depth() == 0 {
        flush_state(state);
    } else {
        dispatch::queue_flush(state.borrow().runtime);
    }
}

fn batch_state<R>(state: &Rc<RefCell<ReactiveState>>, f: impl FnOnce() -> R) -> R {
    let mut guard = BatchGuard::new(Rc::clone(state));
    let result = f();
    if guard.finish() {
        schedule_flush(state);
    }
    result
}

struct BatchGuard {
    state: Rc<RefCell<ReactiveState>>,
    armed: bool,
}

impl BatchGuard {
    fn new(state: Rc<RefCell<ReactiveState>>) -> Self {
        state.borrow_mut().batch_depth += 1;
        Self { state, armed: true }
    }

    fn finish(&mut self) -> bool {
        if !self.armed {
            return false;
        }
        self.armed = false;
        let mut state = self.state.borrow_mut();
        state.batch_depth = state.batch_depth.saturating_sub(1);
        state.batch_depth == 0 && !state.flushing && !state.disposed
    }
}

impl Drop for BatchGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.state.borrow_mut();
            state.batch_depth = state.batch_depth.saturating_sub(1);
        }
    }
}

struct FlushingGuard {
    state: Rc<RefCell<ReactiveState>>,
}

impl FlushingGuard {
    fn new(state: Rc<RefCell<ReactiveState>>) -> Self {
        Self { state }
    }
}

impl Drop for FlushingGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().flushing = false;
    }
}

struct ScopeGuard {
    state: Rc<RefCell<ReactiveState>>,
    id: ScopeId,
}

impl ScopeGuard {
    fn new(state: Rc<RefCell<ReactiveState>>, id: ScopeId) -> Self {
        state.borrow_mut().current_scopes.push(id);
        Self { state, id }
    }
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        if state.current_scopes.last() == Some(&self.id) {
            state.current_scopes.pop();
        }
    }
}

struct CurrentEffectGuard {
    state: Rc<RefCell<ReactiveState>>,
    id: EffectId,
}

impl CurrentEffectGuard {
    fn new(state: Rc<RefCell<ReactiveState>>, id: EffectId) -> Self {
        state.borrow_mut().current_effects.push(id);
        Self { state, id }
    }
}

impl Drop for CurrentEffectGuard {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        if state.current_effects.last() == Some(&self.id) {
            state.current_effects.pop();
        }
    }
}

struct ObserverGuard {
    state: Rc<RefCell<ReactiveState>>,
    observer: Option<Observer>,
}

impl ObserverGuard {
    fn new(state: Rc<RefCell<ReactiveState>>, observer: Option<Observer>) -> Self {
        state.borrow_mut().observers.push(observer);
        Self { state, observer }
    }
}

impl Drop for ObserverGuard {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        if state.observers.last() == Some(&self.observer) {
            state.observers.pop();
        }
    }
}

struct ComputingGuard {
    state: Rc<RefCell<ReactiveState>>,
    id: DerivedId,
}

impl ComputingGuard {
    fn new(state: Rc<RefCell<ReactiveState>>, id: DerivedId) -> Self {
        Self { state, id }
    }
}

impl Drop for ComputingGuard {
    fn drop(&mut self) {
        if let Some(slot) = self.state.borrow_mut().derived.get_mut(self.id.0) {
            slot.computing = false;
        }
    }
}

thread_local! {
    static RUNTIMES: RefCell<HashMap<RuntimeId, Weak<RefCell<ReactiveState>>>> = RefCell::new(HashMap::new());
}

fn register_runtime(id: RuntimeId, state: Weak<RefCell<ReactiveState>>) {
    RUNTIMES.with(|runtimes| {
        runtimes.borrow_mut().insert(id, state);
    });
}

fn unregister_runtime(id: RuntimeId) {
    RUNTIMES.with(|runtimes| {
        runtimes.borrow_mut().remove(&id);
    });
}

pub(crate) fn lookup_state(id: RuntimeId) -> Option<Rc<RefCell<ReactiveState>>> {
    RUNTIMES.with(|runtimes| runtimes.borrow().get(&id).and_then(Weak::upgrade))
}

/// The caller must hold a mutable borrow of this exact type. This helper only
/// exists to keep the public module's internal types aligned.
trait ReactiveStateRef {
    fn borrow(&self) -> Ref<'_, ReactiveState>;
    fn borrow_mut(&self) -> RefMut<'_, ReactiveState>;
}

impl ReactiveStateRef for Rc<RefCell<ReactiveState>> {
    fn borrow(&self) -> Ref<'_, ReactiveState> {
        RefCell::borrow(self)
    }

    fn borrow_mut(&self) -> RefMut<'_, ReactiveState> {
        RefCell::borrow_mut(self)
    }
}
