use crate::backend::DomBackend;
use crate::runtime::{Effect, Runtime, Scope, Signal};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// Reactive item and position handles passed to an each render callback.
///
/// Keyed reconciliation updates these signals in place, preserving the item
/// scope and DOM node identity when an item moves or its index changes.
pub struct EachItem<T: 'static> {
    item: Signal<T>,
    index: Signal<usize>,
}

impl<T: 'static> Copy for EachItem<T> {}
impl<T: 'static> Clone for EachItem<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: 'static> fmt::Debug for EachItem<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EachItem")
            .field("item", &self.item)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> Hash for EachItem<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.item.hash(state);
        self.index.hash(state);
    }
}

impl<T: 'static> PartialEq for EachItem<T> {
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item && self.index == other.index
    }
}

impl<T: 'static> Eq for EachItem<T> {}

impl<T: 'static> EachItem<T> {
    pub fn item(&self) -> Signal<T> {
        self.item
    }

    pub fn index(&self) -> Signal<usize> {
        self.index
    }

    pub fn get_item(&self) -> T
    where
        T: Clone,
    {
        self.item.get()
    }

    pub fn get_index(&self) -> usize {
        self.index.get()
    }
}

/// Handle for a reactive `{#if}` region.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct IfRegion {
    effect: Effect,
}

impl IfRegion {
    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn is_valid(&self) -> bool {
        self.effect.is_valid()
    }

    pub fn dispose(&self) {
        self.effect.dispose();
    }
}

/// Handle for a reactive `{#each}` region.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct EachRegion {
    effect: Effect,
}

impl EachRegion {
    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn is_valid(&self) -> bool {
        self.effect.is_valid()
    }

    pub fn dispose(&self) {
        self.effect.dispose();
    }
}

/// Renders a branch when `condition()` is true.
///
/// The callback receives the branch scope and runtime and returns the branch's
/// top-level nodes. The helper inserts those nodes before `anchor` and removes
/// them when the branch changes or the region is disposed. Reactive reads in
/// the callback are untracked; create effects inside the branch for dynamic
/// DOM updates.
pub fn render_if<B, C, F, I>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    mut condition: C,
    mut render: F,
) -> IfRegion
where
    B: DomBackend,
    C: FnMut() -> bool + 'static,
    F: FnMut(Scope, &Runtime<B>) -> I + 'static,
    I: IntoIterator<Item = B::Node>,
{
    let effect = rt.effect_with(move |rt| {
        if !condition() {
            return None;
        }
        let scope = rt.scope();
        let nodes: Vec<_> = rt
            .untrack(|| rt.with_scope(scope, || render(scope, rt)))
            .into_iter()
            .collect();
        for node in &nodes {
            rt.insert_before(parent, *node, anchor);
        }
        let backend = rt.backend_handle();
        Some(Box::new(move || {
            scope.dispose();
            for node in nodes {
                backend.borrow_mut().remove_node(node);
            }
        }) as Box<dyn FnOnce()>)
    });
    IfRegion { effect }
}

/// Renders an unkeyed each region.
///
/// Items are reconciled by position: existing blocks are updated in place,
/// trailing blocks are disposed on shrink, and new blocks are appended. The
/// callback receives [`EachItem<T>`] and returns top-level nodes. `fallback`
/// renders in its own child scope while the list is empty.
pub fn render_each<B, T, F, R, I, D>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    mut items: F,
    mut render: R,
    mut fallback: Option<D>,
) -> EachRegion
where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    F: FnMut() -> Vec<T> + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I + 'static,
{
    let shared = Rc::new(RefCell::new(None::<UnkeyedState<B, T>>));
    let cleanup_state = Rc::clone(&shared);
    let backend = rt.backend_handle();
    let effect = rt.effect_with_persistent(move |rt| {
        let mount = Mount { parent, anchor };
        let next = items();
        {
            let mut shared = shared.borrow_mut();
            let state = shared.get_or_insert_with(UnkeyedState::default);
            reconcile_unkeyed(
                rt,
                &backend,
                &mount,
                next,
                &mut render,
                &mut fallback,
                state,
            );
        }
        let cleanup_state = Rc::clone(&cleanup_state);
        let cleanup_backend = Rc::clone(&backend);
        Some(Box::new(move || {
            if let Some(mut state) = cleanup_state.borrow_mut().take() {
                state.cleanup(&cleanup_backend);
            }
        }) as Box<dyn FnOnce()>)
    });
    EachRegion { effect }
}

/// Alias that makes the unkeyed reconciliation strategy explicit.
pub fn render_unkeyed_each<B, T, F, R, I, D>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    items: F,
    render: R,
    fallback: Option<D>,
) -> EachRegion
where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    F: FnMut() -> Vec<T> + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I + 'static,
{
    render_each(rt, parent, anchor, items, render, fallback)
}

/// Renders a keyed each region.
///
/// Keys must be unique. Matching keys retain their scope and DOM roots across
/// reorder, insertion, and removal; item and index signals are updated in
/// place. Changed item values update the item signal rather than rebuilding
/// the block. The callback should create effects for DOM that depends on those
/// signals. `fallback` uses its own child scope while the list is empty.
pub fn render_keyed_each<B, T, K, F, R, I, D, KeyFn>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    mut items: F,
    mut key: KeyFn,
    mut render: R,
    mut fallback: Option<D>,
) -> EachRegion
where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    K: Eq + Hash + Clone + 'static,
    F: FnMut() -> Vec<T> + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I + 'static,
    KeyFn: FnMut(&T) -> K + 'static,
{
    let shared = Rc::new(RefCell::new(None::<KeyedState<B, T, K>>));
    let cleanup_state = Rc::clone(&shared);
    let backend = rt.backend_handle();
    let effect = rt.effect_with_persistent(move |rt| {
        let mount = Mount { parent, anchor };
        let next: Vec<_> = items().into_iter().map(|item| (key(&item), item)).collect();
        {
            let mut shared = shared.borrow_mut();
            let state = shared.get_or_insert_with(KeyedState::default);
            reconcile_keyed(
                rt,
                &backend,
                &mount,
                next,
                &mut render,
                &mut fallback,
                state,
            );
        }
        let cleanup_state = Rc::clone(&cleanup_state);
        let cleanup_backend = Rc::clone(&backend);
        Some(Box::new(move || {
            if let Some(mut state) = cleanup_state.borrow_mut().take() {
                state.cleanup(&cleanup_backend);
            }
        }) as Box<dyn FnOnce()>)
    });
    EachRegion { effect }
}

/// Alias matching the `render_each_keyed` spelling.
pub fn render_each_keyed<B, T, K, F, R, I, D, KeyFn>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    items: F,
    key: KeyFn,
    render: R,
    fallback: Option<D>,
) -> EachRegion
where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    K: Eq + Hash + Clone + 'static,
    F: FnMut() -> Vec<T> + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I + 'static,
    KeyFn: FnMut(&T) -> K + 'static,
{
    render_keyed_each(rt, parent, anchor, items, key, render, fallback)
}

impl<B: DomBackend> Runtime<B> {
    pub fn render_if<C, F, I>(
        &self,
        parent: B::Node,
        anchor: B::Node,
        condition: C,
        render: F,
    ) -> IfRegion
    where
        C: FnMut() -> bool + 'static,
        F: FnMut(Scope, &Runtime<B>) -> I + 'static,
        I: IntoIterator<Item = B::Node>,
    {
        render_if(self, parent, anchor, condition, render)
    }

    pub fn render_each<T, F, R, I, D>(
        &self,
        parent: B::Node,
        anchor: B::Node,
        items: F,
        render: R,
        fallback: Option<D>,
    ) -> EachRegion
    where
        T: Clone + PartialEq + 'static,
        F: FnMut() -> Vec<T> + 'static,
        R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
        I: IntoIterator<Item = B::Node>,
        D: FnMut(Scope, &Runtime<B>) -> I + 'static,
    {
        render_each(self, parent, anchor, items, render, fallback)
    }

    pub fn render_unkeyed_each<T, F, R, I, D>(
        &self,
        parent: B::Node,
        anchor: B::Node,
        items: F,
        render: R,
        fallback: Option<D>,
    ) -> EachRegion
    where
        T: Clone + PartialEq + 'static,
        F: FnMut() -> Vec<T> + 'static,
        R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
        I: IntoIterator<Item = B::Node>,
        D: FnMut(Scope, &Runtime<B>) -> I + 'static,
    {
        render_each(self, parent, anchor, items, render, fallback)
    }

    pub fn render_keyed_each<T, K, F, R, I, D, KeyFn>(
        &self,
        parent: B::Node,
        anchor: B::Node,
        items: F,
        key: KeyFn,
        render: R,
        fallback: Option<D>,
    ) -> EachRegion
    where
        T: Clone + PartialEq + 'static,
        K: Eq + Hash + Clone + 'static,
        F: FnMut() -> Vec<T> + 'static,
        R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
        I: IntoIterator<Item = B::Node>,
        D: FnMut(Scope, &Runtime<B>) -> I + 'static,
        KeyFn: FnMut(&T) -> K + 'static,
    {
        render_keyed_each(self, parent, anchor, items, key, render, fallback)
    }

    pub fn render_each_keyed<T, K, F, R, I, D, KeyFn>(
        &self,
        parent: B::Node,
        anchor: B::Node,
        items: F,
        key: KeyFn,
        render: R,
        fallback: Option<D>,
    ) -> EachRegion
    where
        T: Clone + PartialEq + 'static,
        K: Eq + Hash + Clone + 'static,
        F: FnMut() -> Vec<T> + 'static,
        R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I + 'static,
        I: IntoIterator<Item = B::Node>,
        D: FnMut(Scope, &Runtime<B>) -> I + 'static,
        KeyFn: FnMut(&T) -> K + 'static,
    {
        render_keyed_each(self, parent, anchor, items, key, render, fallback)
    }
}

struct Entry<B: DomBackend, T: 'static> {
    scope: Scope,
    item: Signal<T>,
    index: Signal<usize>,
    nodes: Vec<B::Node>,
}

struct KeyedEntry<B: DomBackend, T: 'static, K> {
    entry: Entry<B, T>,
    key: K,
}

struct Fallback<B: DomBackend> {
    scope: Scope,
    nodes: Vec<B::Node>,
}

struct Mount<B: DomBackend> {
    parent: B::Node,
    anchor: B::Node,
}

struct UnkeyedState<B: DomBackend, T: 'static> {
    entries: Vec<Entry<B, T>>,
    fallback: Option<Fallback<B>>,
}

impl<B: DomBackend, T: 'static> Default for UnkeyedState<B, T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            fallback: None,
        }
    }
}

impl<B: DomBackend, T: 'static> UnkeyedState<B, T> {
    fn cleanup(&mut self, backend: &Rc<RefCell<B>>) {
        for entry in self.entries.drain(..) {
            cleanup_entry(backend, entry);
        }
        if let Some(fallback) = self.fallback.take() {
            cleanup_fallback(backend, fallback);
        }
    }
}

struct KeyedState<B: DomBackend, T: 'static, K> {
    entries: Vec<KeyedEntry<B, T, K>>,
    fallback: Option<Fallback<B>>,
}

impl<B: DomBackend, T: 'static, K> Default for KeyedState<B, T, K> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            fallback: None,
        }
    }
}

impl<B: DomBackend, T: 'static, K> KeyedState<B, T, K> {
    fn cleanup(&mut self, backend: &Rc<RefCell<B>>) {
        for entry in self.entries.drain(..) {
            cleanup_entry(backend, entry.entry);
        }
        if let Some(fallback) = self.fallback.take() {
            cleanup_fallback(backend, fallback);
        }
    }
}

fn create_entry<B, T, R, I>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    item: T,
    index: usize,
    render: &mut R,
) -> Entry<B, T>
where
    B: DomBackend,
    T: 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I,
    I: IntoIterator<Item = B::Node>,
{
    let scope = rt.scope();
    let item = rt.with_scope(scope, || rt.signal(item));
    let index = rt.with_scope(scope, || rt.signal(index));
    let handles = EachItem { item, index };
    let nodes: Vec<_> = rt
        .untrack(|| rt.with_scope(scope, || render(scope, rt, handles)))
        .into_iter()
        .collect();
    for node in &nodes {
        rt.insert_before(parent, *node, anchor);
    }
    Entry {
        scope,
        item,
        index,
        nodes,
    }
}

fn update_entry<B: DomBackend, T>(entry: &mut Entry<B, T>, item: &T, index: usize) -> bool
where
    T: Clone + PartialEq + 'static,
{
    if !entry.scope.is_valid() {
        return false;
    }
    if entry.item.with(|current| current != item) {
        entry.item.set(item.clone());
    }
    if entry.index.get() != index {
        entry.index.set(index);
    }
    true
}

fn cleanup_entry<B: DomBackend, T>(backend: &Rc<RefCell<B>>, entry: Entry<B, T>) {
    entry.scope.dispose();
    for node in entry.nodes {
        backend.borrow_mut().remove_node(node);
    }
}

fn create_fallback<B, D, I>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    fallback: &mut D,
) -> Fallback<B>
where
    B: DomBackend,
    D: FnMut(Scope, &Runtime<B>) -> I,
    I: IntoIterator<Item = B::Node>,
{
    let scope = rt.scope();
    let nodes: Vec<_> = rt
        .untrack(|| rt.with_scope(scope, || fallback(scope, rt)))
        .into_iter()
        .collect();
    for node in &nodes {
        rt.insert_before(parent, *node, anchor);
    }
    Fallback { scope, nodes }
}

fn cleanup_fallback<B: DomBackend>(backend: &Rc<RefCell<B>>, fallback: Fallback<B>) {
    fallback.scope.dispose();
    for node in fallback.nodes {
        backend.borrow_mut().remove_node(node);
    }
}

fn reconcile_unkeyed<B, T, R, I, D>(
    rt: &Runtime<B>,
    backend: &Rc<RefCell<B>>,
    mount: &Mount<B>,
    next: Vec<T>,
    render: &mut R,
    fallback: &mut Option<D>,
    state: &mut UnkeyedState<B, T>,
) where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I,
{
    let parent = mount.parent;
    let anchor = mount.anchor;
    if next.is_empty() {
        for entry in state.entries.drain(..) {
            cleanup_entry(backend, entry);
        }
        if state.fallback.is_none() {
            if let Some(fallback) = fallback.as_mut() {
                state.fallback = Some(create_fallback(rt, parent, anchor, fallback));
            }
        }
        return;
    }
    if let Some(fallback) = state.fallback.take() {
        cleanup_fallback(backend, fallback);
    }

    let mut old: Vec<_> = std::mem::take(&mut state.entries)
        .into_iter()
        .map(Some)
        .collect();
    let mut entries = Vec::with_capacity(next.len());
    for (index, item) in next.into_iter().enumerate() {
        if let Some(slot) = old.get_mut(index) {
            if let Some(entry) = slot {
                if rt.untrack(|| update_entry(entry, &item, index)) {
                    entries.push(slot.take().expect("entry was present"));
                    continue;
                }
            }
            if let Some(entry) = slot.take() {
                cleanup_entry(backend, entry);
            }
        }
        entries.push(create_entry(rt, parent, anchor, item, index, render));
    }
    for entry in old.into_iter().skip(entries.len()).flatten() {
        cleanup_entry(backend, entry);
    }
    for entry in &entries {
        move_before(rt, parent, anchor, &entry.nodes);
    }
    state.entries = entries;
}

fn reconcile_keyed<B, T, K, R, I, D>(
    rt: &Runtime<B>,
    backend: &Rc<RefCell<B>>,
    mount: &Mount<B>,
    next: Vec<(K, T)>,
    render: &mut R,
    fallback: &mut Option<D>,
    state: &mut KeyedState<B, T, K>,
) where
    B: DomBackend,
    T: Clone + PartialEq + 'static,
    K: Eq + Hash + Clone + 'static,
    R: FnMut(Scope, &Runtime<B>, EachItem<T>) -> I,
    I: IntoIterator<Item = B::Node>,
    D: FnMut(Scope, &Runtime<B>) -> I,
{
    let parent = mount.parent;
    let anchor = mount.anchor;
    if next.is_empty() {
        for entry in state.entries.drain(..) {
            cleanup_entry(backend, entry.entry);
        }
        if state.fallback.is_none() {
            if let Some(fallback) = fallback.as_mut() {
                state.fallback = Some(create_fallback(rt, parent, anchor, fallback));
            }
        }
        return;
    }
    if let Some(fallback) = state.fallback.take() {
        cleanup_fallback(backend, fallback);
    }

    let mut seen = HashMap::with_capacity(next.len());
    for (index, (key, _)) in next.iter().enumerate() {
        if seen.insert(key.clone(), index).is_some() {
            panic!("render_keyed_each requires unique keys");
        }
    }

    let mut old: Vec<_> = std::mem::take(&mut state.entries)
        .into_iter()
        .map(Some)
        .collect();
    let mut positions: HashMap<K, usize> = HashMap::with_capacity(old.len());
    for (index, slot) in old.iter().enumerate() {
        if let Some(entry) = slot {
            positions.insert(entry.key.clone(), index);
        }
    }
    let mut used = vec![false; old.len()];
    let mut entries = Vec::with_capacity(next.len());
    for (index, (key, item)) in next.into_iter().enumerate() {
        let old_index = positions.get(&key).copied().filter(|old| !used[*old]);
        if let Some(old_index) = old_index {
            used[old_index] = true;
            let mut keyed = old[old_index].take().expect("keyed entry was present");
            if !rt.untrack(|| update_entry(&mut keyed.entry, &item, index)) {
                cleanup_entry(backend, keyed.entry);
                entries.push(KeyedEntry {
                    entry: create_entry(rt, parent, anchor, item, index, render),
                    key,
                });
                continue;
            }
            keyed.key = key;
            entries.push(keyed);
        } else {
            entries.push(KeyedEntry {
                entry: create_entry(rt, parent, anchor, item, index, render),
                key,
            });
        }
    }
    for (index, slot) in old.into_iter().enumerate() {
        if !used[index] {
            if let Some(entry) = slot {
                cleanup_entry(backend, entry.entry);
            }
        }
    }
    for entry in &entries {
        move_before(rt, parent, anchor, &entry.entry.nodes);
    }
    state.entries = entries;
}

fn move_before<B: DomBackend>(
    rt: &Runtime<B>,
    parent: B::Node,
    anchor: B::Node,
    nodes: &[B::Node],
) {
    for node in nodes {
        rt.insert_before(parent, *node, anchor);
    }
}
