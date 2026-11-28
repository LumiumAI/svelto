//! `web-sys` DOM backend for browser and extension targets.
//!
//! [`WebBackend`] maps the runtime's opaque node handles to stable `u32` IDs and
//! owns the real browser DOM nodes, event-listener closures, and stylesheets
//! created through [`svelte_runtime::DomBackend`]. It targets
//! `wasm32-unknown-unknown` and is safe to construct lazily from browser
//! extension content scripts: mounting never assumes script-load-time globals,
//! a `<body>` element, or a particular module entry point.
//!
//! # Mounting `examples/counter-web`
//!
//! The generated component from `examples/counter-web` is backend-generic, so a
//! browser entry point only needs to choose a host element and keep the runtime
//! alive for as long as the component is mounted:
//!
//! ```ignore
//! use svelte_backend_web::WebBackend;
//! use svelte_runtime::Runtime;
//! use wasm_bindgen::JsValue;
//! use web_sys::Element;
//!
//! fn mount_counter(host: &Element) -> Result<(), JsValue> {
//!     let backend = WebBackend::mount_to_element(host)?;
//!     let root = backend.root();
//!     let runtime = Runtime::new(backend);
//!
//!     counter_web::mount(&runtime, root, counter_web::Props::default());
//!
//!     // A real application stores the runtime in a thread-local or static for
//!     // the lifetime of the mount. Dropping the last handle disposes the
//!     // root scope and lets the backend remove its nodes and listeners.
//!     std::mem::forget(runtime);
//!     Ok(())
//! }
//! ```
//!
//! Use [`WebBackend::mount_to_shadow_root`] instead to attach an open shadow
//! root to the host element. Styles are then injected into that shadow root
//! instead of `document.head`, and [`WebBackend::root`] is the shadow root node.
//!
//! ```ignore
//! let backend = WebBackend::mount_to_shadow_root(host)?;
//! let root = backend.root();
//! let runtime = Runtime::new(backend);
//! counter_web::mount(&runtime, root, counter_web::Props::default());
//! ```
//!
//! Event handlers registered through [`svelte_runtime::Runtime`] stay batched:
//! the runtime wraps each handler before it reaches the backend, so a native
//! browser event flushes reactive updates once at the end of dispatch. Each
//! backend listener closure is retained until
//! [`svelte_runtime::DomBackend::remove_event_listener`], subtree removal, or
//! [`WebBackend::clear`].

#![deny(missing_docs)]
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt;

use svelte_runtime::DomBackend;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    Document, Element, Event, HtmlStyleElement, Node, ShadowRoot, ShadowRootInit, ShadowRootMode,
};

/// Backend node kinds tracked by [`WebBackend`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum NodeKind {
    /// The external mount container (an element or a shadow root).
    Root,
    /// A real DOM element.
    Element,
    /// A real DOM text node.
    Text,
    /// A real DOM comment node. Anchors use this kind too.
    Comment,
}

struct NodeRecord {
    node: Node,
    kind: NodeKind,
    parent: Option<u32>,
    children: Vec<u32>,
}

struct Stylesheet {
    node: Node,
    css: String,
    refs: usize,
}

type Listener = Closure<dyn FnMut(Event)>;

/// A `web-sys` backend rooted at an element or an open shadow root.
///
/// Nodes are real browser DOM nodes referenced by stable `u32` handles. Removing
/// a handle removes its whole tracked subtree and disposes every listener and
/// stylesheet owned by the backend when the backend itself is dropped.
pub struct WebBackend {
    document: Document,
    root: u32,
    style_root: Node,
    shadow_root: Option<ShadowRoot>,
    nodes: Vec<Option<NodeRecord>>,
    free: Vec<u32>,
    listeners: HashMap<u32, HashMap<String, Vec<Listener>>>,
    stylesheets: HashMap<String, Stylesheet>,
}

impl WebBackend {
    /// Mounts into an existing element.
    ///
    /// The returned backend's [`root`](Self::root) is `element`. Created nodes
    /// are detached until the caller appends them. Styles are injected into the
    /// document's `<head>`, falling back to the document element when a content
    /// script runs before `<head>` exists.
    ///
    /// Returns an error when the element has no owner document or the document
    /// has no usable style container.
    pub fn mount_to_element(element: &Element) -> Result<Self, JsValue> {
        let document = owner_document(element)?;
        let style_root = document
            .head()
            .map(|head| node_of(&head))
            .or_else(|| document.document_element().map(|root| node_of(&root)))
            .ok_or_else(|| {
                JsValue::from_str(
                    "svelte-backend-web: mount document has no head or document element",
                )
            })?;
        Ok(Self::new(document, node_of(element), style_root, None))
    }

    /// Reuses or attaches an open shadow root on `host` and mounts into it.
    ///
    /// The returned backend's [`root`](Self::root) is the shadow root. Styles
    /// are injected inside it so the mounted component is isolated from page
    /// styles. An existing open root is reused, allowing remounts after a
    /// backend is dropped.
    pub fn mount_to_shadow_root(host: &Element) -> Result<Self, JsValue> {
        let document = owner_document(host)?;
        let shadow_root = match host.shadow_root() {
            Some(root) => root,
            None => host.attach_shadow(&ShadowRootInit::new(ShadowRootMode::Open))?,
        };
        let root = node_of(&shadow_root);
        Ok(Self::new(document, root.clone(), root, Some(shadow_root)))
    }

    fn new(
        document: Document,
        root_node: Node,
        style_root: Node,
        shadow_root: Option<ShadowRoot>,
    ) -> Self {
        let mut backend = Self {
            document,
            root: 0,
            style_root,
            shadow_root,
            nodes: Vec::new(),
            free: Vec::new(),
            listeners: HashMap::new(),
            stylesheets: HashMap::new(),
        };
        backend.root = backend.allocate(root_node, NodeKind::Root);
        backend
    }

    /// Returns the stable handle for the mount container.
    ///
    /// Pass this handle as the generated component's `parent` argument. The
    /// container is external, so `remove_node` with this handle is a no-op; use
    /// [`clear`](Self::clear) to remove mounted content while keeping the host.
    pub fn root(&self) -> u32 {
        self.root
    }

    /// Returns the live DOM node for `node`, or `None` after it was removed.
    pub fn node(&self, node: u32) -> Option<&Node> {
        self.nodes
            .get(node as usize)
            .and_then(Option::as_ref)
            .map(|record| &record.node)
    }

    /// Returns a cloned [`Element`] when `node` is a live element.
    pub fn element(&self, node: u32) -> Option<Element> {
        self.node(node)
            .and_then(|node| node.dyn_ref::<Element>().cloned())
    }

    /// Returns the mount container's live DOM node.
    pub fn root_node(&self) -> Option<&Node> {
        self.node(self.root)
    }

    /// Returns the document used to create nodes and browser events.
    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Returns the shadow root when mounted through
    /// [`mount_to_shadow_root`](Self::mount_to_shadow_root).
    pub fn shadow_root(&self) -> Option<&ShadowRoot> {
        self.shadow_root.as_ref()
    }

    /// Returns the container used for injected styles.
    ///
    /// This is `document.head` (or the document element fallback) for element
    /// mounts and the shadow root for shadow mounts.
    pub fn style_root(&self) -> &Node {
        &self.style_root
    }

    /// Returns the number of live tracked nodes, including the mount root.
    pub fn live_node_count(&self) -> usize {
        self.nodes.iter().flatten().count()
    }

    /// Returns the number of listener closures registered on `node`.
    pub fn listener_count(&self, node: u32) -> usize {
        self.listeners
            .get(&node)
            .map_or(0, |events| events.values().map(Vec::len).sum())
    }

    /// Returns the retained CSS for a stylesheet registered under `id`.
    pub fn stylesheet(&self, id: &str) -> Option<&str> {
        self.stylesheets.get(id).map(|style| style.css.as_str())
    }

    /// Returns the number of live injected stylesheets.
    pub fn stylesheet_count(&self) -> usize {
        self.stylesheets.len()
    }

    /// Removes every node, listener, and stylesheet owned by this backend.
    ///
    /// The external mount element (or shadow host) and the shadow root itself
    /// are left in place; created children and injected `<style>` elements are
    /// removed. The root handle remains valid and can be reused for a new
    /// mount. This method is idempotent.
    pub fn clear(&mut self) {
        let style_ids: Vec<String> = self.stylesheets.keys().cloned().collect();
        for id in style_ids {
            remove_stylesheet_force(&mut self.stylesheets, &id);
        }

        let root = self.root;
        let node_ids: Vec<u32> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(id, record)| *id as u32 != root && record.is_some())
            .map(|(id, _)| id as u32)
            .collect();

        for &node in &node_ids {
            self.remove_all_listeners(node);
        }
        self.remove_all_listeners(root);
        for node in node_ids {
            if let Some(record) = self.nodes.get_mut(node as usize).and_then(Option::take) {
                if let Some(parent) = record.node.parent_node() {
                    let _ = parent.remove_child(&record.node);
                }
            }
        }

        if let Some(record) = self.nodes.get_mut(root as usize).and_then(Option::as_mut) {
            record.children.clear();
        }
        self.free = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(id, record)| *id as u32 != root && record.is_none())
            .map(|(id, _)| id as u32)
            .collect();
    }

    fn allocate(&mut self, node: Node, kind: NodeKind) -> u32 {
        let record = NodeRecord {
            node,
            kind,
            parent: None,
            children: Vec::new(),
        };
        if let Some(id) = self.free.pop() {
            self.nodes[id as usize] = Some(record);
            id
        } else {
            let id = self.nodes.len() as u32;
            self.nodes.push(Some(record));
            id
        }
    }

    fn subtree_ids(&self, node: u32) -> Vec<u32> {
        let mut ids = Vec::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            let Some(Some(record)) = self.nodes.get(current as usize) else {
                continue;
            };
            ids.push(current);
            stack.extend(record.children.iter().rev().copied());
        }
        ids
    }

    fn is_ancestor(&self, ancestor: u32, mut node: u32) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            let Some(Some(record)) = self.nodes.get(node as usize) else {
                return false;
            };
            match record.parent {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn detach_tracked(&mut self, node: u32) {
        let old_parent = self
            .nodes
            .get(node as usize)
            .and_then(Option::as_ref)
            .and_then(|record| record.parent);
        if let Some(old_parent) = old_parent {
            if let Some(Some(record)) = self.nodes.get_mut(old_parent as usize) {
                record.children.retain(|child| *child != node);
            }
        }
        if let Some(Some(record)) = self.nodes.get_mut(node as usize) {
            record.parent = None;
        }
    }

    fn remove_subtree(&mut self, node: u32) {
        if node == self.root {
            return;
        }
        let Some(record) = self.nodes.get(node as usize).and_then(Option::as_ref) else {
            return;
        };
        let dom_node = record.node.clone();
        let parent = record.parent;
        let ids = self.subtree_ids(node);

        if let Some(dom_parent) = dom_node.parent_node() {
            let _ = dom_parent.remove_child(&dom_node);
        }
        if let Some(parent) = parent {
            if let Some(Some(record)) = self.nodes.get_mut(parent as usize) {
                record.children.retain(|child| *child != node);
            }
        }
        for id in ids {
            self.remove_all_listeners(id);
            if let Some(slot) = self.nodes.get_mut(id as usize) {
                *slot = None;
            }
            self.free.push(id);
        }
    }

    fn remove_all_listeners(&mut self, node: u32) {
        let Some(events) = self.listeners.remove(&node) else {
            return;
        };
        let Some(target) = self.node(node).cloned() else {
            return;
        };
        for (event, closures) in events {
            for closure in closures {
                let callback: &js_sys::Function = closure.as_ref().unchecked_ref();
                let _ = target.remove_event_listener_with_callback(&event, callback);
            }
        }
    }

    fn total_listener_count(&self) -> usize {
        self.listeners
            .values()
            .flat_map(HashMap::values)
            .map(Vec::len)
            .sum()
    }
}

impl fmt::Debug for WebBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebBackend")
            .field("root", &self.root)
            .field("shadow_root", &self.shadow_root.is_some())
            .field("live_nodes", &self.live_node_count())
            .field("listeners", &self.total_listener_count())
            .field("stylesheets", &self.stylesheets.len())
            .finish()
    }
}

impl Drop for WebBackend {
    fn drop(&mut self) {
        self.clear();
    }
}

impl DomBackend for WebBackend {
    type Node = u32;
    type Event = Event;

    fn create_element(&mut self, tag: &str) -> Self::Node {
        let element = match self.document.create_element(tag) {
            Ok(element) => Ok(element),
            Err(_) => self.document.create_element("div"),
        };
        match element {
            Ok(element) => self.allocate(node_of(&element), NodeKind::Element),
            Err(_) => self.create_comment(),
        }
    }

    fn create_text(&mut self, text: &str) -> Self::Node {
        let text = self.document.create_text_node(text);
        self.allocate(node_of(&text), NodeKind::Text)
    }

    fn create_anchor(&mut self) -> Self::Node {
        self.create_comment()
    }

    fn create_comment(&mut self) -> Self::Node {
        let comment = self.document.create_comment("");
        self.allocate(node_of(&comment), NodeKind::Comment)
    }

    fn set_text(&mut self, node: Self::Node, text: &str) {
        if let Some(Some(record)) = self.nodes.get(node as usize) {
            if matches!(record.kind, NodeKind::Text | NodeKind::Comment) {
                record.node.set_node_value(Some(text));
            }
        }
    }

    fn set_attr(&mut self, node: Self::Node, name: &str, value: &str) {
        if let Some(element) = self.element(node) {
            let _ = element.set_attribute(name, value);
        }
    }

    fn remove_attr(&mut self, node: Self::Node, name: &str) {
        if let Some(element) = self.element(node) {
            let _ = element.remove_attribute(name);
        }
    }

    fn toggle_class(&mut self, node: Self::Node, class_name: &str, active: bool) {
        if let Some(element) = self.element(node) {
            let _ = element.class_list().toggle_with_force(class_name, active);
        }
    }

    fn append_child(&mut self, parent: Self::Node, child: Self::Node) {
        if parent == child || self.is_ancestor(child, parent) {
            return;
        }
        let (Some(parent_node), Some(child_node)) =
            (self.node(parent).cloned(), self.node(child).cloned())
        else {
            return;
        };
        if parent_node.append_child(&child_node).is_err() {
            return;
        }
        self.detach_tracked(child);
        if let Some(Some(record)) = self.nodes.get_mut(parent as usize) {
            record.children.push(child);
        }
        if let Some(Some(record)) = self.nodes.get_mut(child as usize) {
            record.parent = Some(parent);
        }
    }

    fn insert_before(&mut self, parent: Self::Node, child: Self::Node, anchor: Self::Node) {
        if parent == child || child == anchor || self.is_ancestor(child, parent) {
            return;
        }
        let anchor_is_child = self
            .nodes
            .get(parent as usize)
            .and_then(Option::as_ref)
            .is_some_and(|record| record.children.contains(&anchor));
        if !anchor_is_child {
            return;
        }
        let (Some(parent_node), Some(child_node), Some(anchor_node)) = (
            self.node(parent).cloned(),
            self.node(child).cloned(),
            self.node(anchor).cloned(),
        ) else {
            return;
        };
        if parent_node
            .insert_before(&child_node, Some(&anchor_node))
            .is_err()
        {
            return;
        }
        self.detach_tracked(child);
        if let Some(Some(record)) = self.nodes.get_mut(parent as usize) {
            let index = record
                .children
                .iter()
                .position(|candidate| *candidate == anchor)
                .unwrap_or(record.children.len());
            record.children.insert(index, child);
        }
        if let Some(Some(record)) = self.nodes.get_mut(child as usize) {
            record.parent = Some(parent);
        }
    }

    fn remove_node(&mut self, node: Self::Node) {
        self.remove_subtree(node);
    }

    fn add_event_listener(
        &mut self,
        node: Self::Node,
        event: &str,
        handler: Box<dyn FnMut(Self::Event)>,
    ) {
        let Some(target) = self.node(node).cloned() else {
            return;
        };
        let closure: Listener = Closure::new(handler);
        if target
            .add_event_listener_with_callback(event, closure.as_ref().unchecked_ref())
            .is_err()
        {
            return;
        }
        self.listeners
            .entry(node)
            .or_default()
            .entry(event.to_owned())
            .or_default()
            .push(closure);
    }

    fn inject_stylesheet(&mut self, id: &str, css: &str) {
        if let Some(existing) = self.stylesheets.get_mut(id) {
            if existing.css == css {
                existing.refs += 1;
                return;
            }
            remove_stylesheet_force(&mut self.stylesheets, id);
        }
        let Ok(element) = self.document.create_element("style") else {
            return;
        };
        let style: HtmlStyleElement = element.unchecked_into();
        style.set_text_content(Some(css));
        let _ = style.set_attribute("data-svelto-style", id);
        let node = node_of(&style);
        if self.style_root.append_child(&node).is_err() {
            return;
        }
        self.stylesheets.insert(
            id.to_owned(),
            Stylesheet {
                node,
                css: css.to_owned(),
                refs: 1,
            },
        );
    }

    fn remove_event_listener(&mut self, node: Self::Node, event: &str) {
        let closures = self
            .listeners
            .get_mut(&node)
            .and_then(|events| events.remove(event));
        if self
            .listeners
            .get(&node)
            .is_some_and(|events| events.is_empty())
        {
            self.listeners.remove(&node);
        }
        let Some(closures) = closures else {
            return;
        };
        let Some(target) = self.node(node).cloned() else {
            return;
        };
        for closure in closures {
            let callback: &js_sys::Function = closure.as_ref().unchecked_ref();
            let _ = target.remove_event_listener_with_callback(event, callback);
        }
    }

    fn remove_stylesheet(&mut self, id: &str) {
        let Some(stylesheet) = self.stylesheets.get_mut(id) else {
            return;
        };
        if stylesheet.refs > 1 {
            stylesheet.refs -= 1;
            return;
        }
        remove_stylesheet_force(&mut self.stylesheets, id);
    }
}

fn remove_stylesheet_force(stylesheets: &mut HashMap<String, Stylesheet>, id: &str) {
    let Some(stylesheet) = stylesheets.remove(id) else {
        return;
    };
    if let Some(parent) = stylesheet.node.parent_node() {
        let _ = parent.remove_child(&stylesheet.node);
    }
}

fn node_of<T: AsRef<Node>>(value: &T) -> Node {
    value.as_ref().clone()
}

fn owner_document(element: &Element) -> Result<Document, JsValue> {
    element
        .owner_document()
        .or_else(|| web_sys::window().and_then(|window| window.document()))
        .ok_or_else(|| JsValue::from_str("svelte-backend-web: mount element has no owner document"))
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use svelte_runtime::{DomBackend, Runtime};
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn document() -> Document {
        web_sys::window()
            .and_then(|window| window.document())
            .expect("browser document")
    }

    fn make_host(document: &Document) -> Element {
        let host = document.create_element("div").expect("host element");
        document
            .body()
            .expect("body element")
            .append_child(&host)
            .expect("host appended");
        host
    }

    #[wasm_bindgen_test]
    fn node_mutation_and_subtree_cleanup_work() {
        let document = document();
        let host = make_host(&document);
        let mut backend = WebBackend::mount_to_element(&host).expect("mount");

        let root = backend.root();
        let parent = backend.create_element("section");
        let first = backend.create_text("first");
        let second = backend.create_text("second");
        backend.append_child(parent, first);
        backend.insert_before(parent, second, first);
        backend.append_child(root, parent);
        backend.set_text(second, "second!");
        backend.set_attr(parent, "data-kind", "demo");
        backend.toggle_class(parent, "active", true);

        let parent_element = backend.element(parent).expect("element accessor");
        assert_eq!(parent_element.tag_name(), "SECTION");
        assert_eq!(
            parent_element.get_attribute("data-kind").as_deref(),
            Some("demo")
        );
        assert!(parent_element.class_list().contains("active"));
        assert_eq!(
            parent_element.text_content().as_deref(),
            Some("second!first")
        );

        backend.remove_node(first);
        assert!(backend.node(first).is_none());
        assert_eq!(parent_element.text_content().as_deref(), Some("second!"));
        assert_eq!(backend.live_node_count(), 3);

        backend.remove_node(parent);
        assert!(backend.node(parent).is_none());
        assert_eq!(host.inner_html(), "");
        assert_eq!(backend.live_node_count(), 1);

        host.remove();
    }

    #[wasm_bindgen_test]
    fn runtime_events_batch_and_scope_cleanup_removes_listeners() {
        let document = document();
        let host = make_host(&document);
        let backend = WebBackend::mount_to_element(&host).expect("mount");
        let root = backend.root();
        let runtime = Runtime::new(backend);

        let count = runtime.signal(0);
        let effect_runs = Rc::new(Cell::new(0));
        let observed_runs = Rc::clone(&effect_runs);
        let (scope, button) = runtime.scope_with(|| {
            let button = runtime.create_element("button");
            let text = runtime.create_text("0");
            runtime.append_child(button, text);
            runtime.append_child(root, button);
            runtime.own_node(button);
            runtime.effect_with(move |runtime| {
                runtime.set_text(text, &count.get().to_string());
                observed_runs.set(observed_runs.get() + 1);
                None
            });
            runtime.add_event_listener(
                button,
                "click",
                Box::new(move |_event| {
                    count.update(|value| *value += 1);
                    count.update(|value| *value += 2);
                }),
            );
            button
        });

        let button_node = runtime
            .with_backend(|backend| backend.node(button).cloned())
            .expect("button node");
        assert_eq!(
            button_node.text_content().as_deref(),
            Some("0"),
            "initial effect render"
        );
        assert_eq!(effect_runs.get(), 1);

        button_node
            .dispatch_event(&Event::new("click").expect("click event"))
            .expect("dispatch");
        assert_eq!(count.get(), 3);
        assert_eq!(effect_runs.get(), 2);
        assert_eq!(
            button_node.text_content().as_deref(),
            Some("3"),
            "one batched effect flush"
        );
        assert_eq!(
            runtime.with_backend(|backend| backend.listener_count(button)),
            1
        );

        button_node
            .dispatch_event(&Event::new("click").expect("click event"))
            .expect("dispatch");
        assert_eq!(count.get(), 6);
        assert_eq!(effect_runs.get(), 3);

        scope.dispose();
        assert_eq!(
            runtime.with_backend(|backend| backend.listener_count(button)),
            0
        );
        assert!(runtime.with_backend(|backend| backend.node(button).is_none()));
        assert_eq!(host.inner_html(), "");

        host.remove();
    }

    #[wasm_bindgen_test]
    fn shared_stylesheet_ids_are_reference_counted() {
        let document = document();
        let host = make_host(&document);
        let mut backend = WebBackend::mount_to_element(&host).expect("mount");
        let selector = "style[data-svelto-style=\"shared\"]";

        backend.inject_stylesheet("shared", ".x{color:red}");
        backend.inject_stylesheet("shared", ".x{color:red}");
        assert_eq!(backend.stylesheet_count(), 1);
        backend.remove_stylesheet("shared");
        assert_eq!(backend.stylesheet_count(), 1);
        assert!(document.query_selector(selector).expect("query").is_some());
        backend.remove_stylesheet("shared");
        assert_eq!(backend.stylesheet_count(), 0);
        assert!(document.query_selector(selector).expect("query").is_none());

        host.remove();
    }

    #[wasm_bindgen_test]
    fn stylesheets_are_removed_from_head_and_shadow_root() {
        let document = document();
        let host = make_host(&document);
        let mut backend = WebBackend::mount_to_element(&host).expect("mount");
        let selector = "style[data-svelto-style=\"scope-a\"]";

        backend.inject_stylesheet("scope-a", ".a{color:red}");
        assert_eq!(backend.stylesheet("scope-a"), Some(".a{color:red}"));
        assert_eq!(backend.stylesheet_count(), 1);
        assert!(document.query_selector(selector).expect("query").is_some());

        backend.remove_stylesheet("scope-a");
        assert_eq!(backend.stylesheet_count(), 0);
        assert!(document.query_selector(selector).expect("query").is_none());

        backend.inject_stylesheet("scope-b", ".b{color:blue}");
        backend.clear();
        assert_eq!(backend.stylesheet_count(), 0);
        assert!(
            document
                .query_selector("style[data-svelto-style=\"scope-b\"]")
                .expect("query")
                .is_none()
        );
        host.remove();
    }

    #[wasm_bindgen_test]
    fn shadow_root_mount_cleans_nodes_listeners_and_styles() {
        let document = document();
        let host = make_host(&document);
        let mut backend = WebBackend::mount_to_shadow_root(&host).expect("shadow mount");
        assert!(backend.shadow_root().is_some());
        assert!(backend.root_node().is_some());

        let child = backend.create_element("p");
        let text = backend.create_text("shadow");
        backend.append_child(child, text);
        let root = backend.root();
        backend.append_child(root, child);
        backend.inject_stylesheet("scope", "p{color:blue}");

        let shadow_root = backend.shadow_root().expect("shadow root").clone();
        assert!(shadow_root.inner_html().contains("<p>shadow</p>"));
        assert!(shadow_root.inner_html().contains("<style"));

        let clicks = Rc::new(Cell::new(0));
        let handler_clicks = Rc::clone(&clicks);
        backend.add_event_listener(
            child,
            "click",
            Box::new(move |_event| handler_clicks.set(handler_clicks.get() + 1)),
        );
        let child_node = backend.node(child).expect("child node").clone();
        child_node
            .dispatch_event(&Event::new("click").expect("click event"))
            .expect("dispatch");
        assert_eq!(clicks.get(), 1);
        assert_eq!(backend.listener_count(child), 1);

        backend.remove_event_listener(child, "click");
        assert_eq!(backend.listener_count(child), 0);
        child_node
            .dispatch_event(&Event::new("click").expect("click event"))
            .expect("dispatch");
        assert_eq!(clicks.get(), 1);

        let root_clicks = Rc::new(Cell::new(0));
        let handler_root_clicks = Rc::clone(&root_clicks);
        backend.add_event_listener(
            root,
            "click",
            Box::new(move |_event| {
                handler_root_clicks.set(handler_root_clicks.get() + 1);
            }),
        );
        assert_eq!(backend.listener_count(root), 1);

        backend.clear();
        assert!(backend.node(child).is_none());
        assert_eq!(backend.live_node_count(), 1);
        assert_eq!(backend.stylesheet_count(), 0);
        assert_eq!(backend.listener_count(root), 0);
        assert_eq!(shadow_root.inner_html(), "");
        assert_eq!(clicks.get(), 1);
        assert_eq!(root_clicks.get(), 0);

        drop(backend);
        let remounted =
            WebBackend::mount_to_shadow_root(&host).expect("reuse existing shadow root");
        assert!(remounted.shadow_root().is_some());
        drop(remounted);

        host.remove();
    }
}
