use crate::backend::DomBackend;
use crate::dispatch;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};
use std::rc::Rc;

/// Stable, never-reused node identity used by [`MockDomBackend`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct MockNode(pub u64);

/// Event delivered by [`MockDomBackend::dispatch`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MockEvent {
    pub target: MockNode,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum NodeKind {
    Root,
    Element {
        tag: String,
        attrs: BTreeMap<String, String>,
        classes: BTreeSet<String>,
    },
    Text(String),
    Comment(String),
}

struct MockNodeRecord {
    parent: Option<MockNode>,
    children: Vec<MockNode>,
    kind: NodeKind,
    listeners: Vec<MockListener>,
}

struct MockListener {
    event: String,
    handler: Rc<RefCell<dyn FnMut(MockEvent)>>,
}

/// A deterministic operation recorded by [`MockDomBackend`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MockOperation {
    CreateElement {
        node: MockNode,
        tag: String,
    },
    CreateText {
        node: MockNode,
        text: String,
    },
    CreateAnchor {
        node: MockNode,
    },
    CreateComment {
        node: MockNode,
    },
    SetText {
        node: MockNode,
        text: String,
    },
    SetAttr {
        node: MockNode,
        name: String,
        value: String,
    },
    RemoveAttr {
        node: MockNode,
        name: String,
    },
    ToggleClass {
        node: MockNode,
        class_name: String,
        active: bool,
    },
    AppendChild {
        parent: MockNode,
        child: MockNode,
    },
    InsertBefore {
        parent: MockNode,
        child: MockNode,
        anchor: MockNode,
    },
    RemoveNode {
        node: MockNode,
    },
    AddEventListener {
        node: MockNode,
        event: String,
        listener_id: u64,
    },
    RemoveEventListeners {
        node: MockNode,
        event: String,
    },
    InjectStylesheet {
        id: String,
        css: String,
    },
    RemoveStylesheet {
        id: String,
    },
    DispatchEvent {
        node: MockNode,
        event: String,
    },
}

/// A small, deterministic DOM used by runtime and generated-code tests.
///
/// The root is node `#0`; all later IDs increase monotonically, including IDs
/// of removed nodes. `snapshot()` provides canonical, ID-independent output.
pub struct MockDomBackend {
    nodes: Vec<Option<MockNodeRecord>>,
    next_node: u64,
    next_listener: u64,
    stylesheets: BTreeMap<String, String>,
    operations: Vec<MockOperation>,
}

impl MockDomBackend {
    pub fn new() -> Self {
        Self {
            nodes: vec![Some(MockNodeRecord {
                parent: None,
                children: Vec::new(),
                kind: NodeKind::Root,
                listeners: Vec::new(),
            })],
            next_node: 1,
            next_listener: 1,
            stylesheets: BTreeMap::new(),
            operations: Vec::new(),
        }
    }

    pub fn root(&self) -> MockNode {
        MockNode(0)
    }

    pub fn operations(&self) -> &[MockOperation] {
        &self.operations
    }

    pub fn clear_operations(&mut self) {
        self.operations.clear();
    }

    pub fn parent(&self, node: MockNode) -> Option<MockNode> {
        self.record(node).and_then(|record| record.parent)
    }

    pub fn children(&self, node: MockNode) -> &[MockNode] {
        self.record(node)
            .map_or(&[], |record| record.children.as_slice())
    }

    pub fn tag(&self, node: MockNode) -> Option<&str> {
        match &self.record(node)?.kind {
            NodeKind::Element { tag, .. } => Some(tag),
            _ => None,
        }
    }

    pub fn text(&self, node: MockNode) -> Option<&str> {
        match &self.record(node)?.kind {
            NodeKind::Text(text) | NodeKind::Comment(text) => Some(text),
            _ => None,
        }
    }

    pub fn attributes(&self, node: MockNode) -> BTreeMap<String, String> {
        match self.record(node).map(|record| &record.kind) {
            Some(NodeKind::Element { attrs, .. }) => attrs.clone(),
            _ => BTreeMap::new(),
        }
    }

    pub fn classes(&self, node: MockNode) -> BTreeSet<String> {
        match self.record(node).map(|record| &record.kind) {
            Some(NodeKind::Element { classes, .. }) => classes.clone(),
            _ => BTreeSet::new(),
        }
    }

    pub fn text_content(&self, node: MockNode) -> String {
        let Some(record) = self.record(node) else {
            return String::new();
        };
        let mut text = match &record.kind {
            NodeKind::Text(text) | NodeKind::Comment(text) => text.clone(),
            _ => String::new(),
        };
        for child in &record.children {
            text.push_str(&self.text_content(*child));
        }
        text
    }

    pub fn listener_count(&self, node: MockNode) -> usize {
        self.record(node).map_or(0, |record| record.listeners.len())
    }

    pub fn total_listener_count(&self) -> usize {
        self.nodes
            .iter()
            .flatten()
            .map(|record| record.listeners.len())
            .sum()
    }

    pub fn stylesheet(&self, id: &str) -> Option<&str> {
        self.stylesheets.get(id).map(String::as_str)
    }

    pub fn stylesheet_count(&self) -> usize {
        self.stylesheets.len()
    }

    pub fn live_node_count(&self) -> usize {
        self.nodes.iter().flatten().count()
    }

    /// Returns a canonical tree without node IDs.
    pub fn snapshot(&self) -> String {
        let mut output = String::new();
        self.write_snapshot(self.root(), 0, false, &mut output);
        output
    }

    /// Returns a canonical tree with stable node IDs, useful for identity
    /// assertions.
    pub fn snapshot_with_ids(&self) -> String {
        let mut output = String::new();
        self.write_snapshot(self.root(), 0, true, &mut output);
        output
    }

    /// Dispatches an event immediately. Runtime-wrapped handlers are batched,
    /// but flushing is deferred until the backend borrow ends. When invoking
    /// this low-level method directly, call [`crate::Runtime::flush`]
    /// afterwards. [`crate::Runtime::dispatch_event`] does that automatically
    /// for this backend.
    pub fn dispatch(&mut self, node: MockNode, event: &str) {
        let _dispatch_guard = dispatch::EventGuard::new(false);
        let handlers: Vec<_> = self
            .record(node)
            .into_iter()
            .flat_map(|record| record.listeners.iter())
            .filter(|listener| listener.event == event)
            .map(|listener| Rc::clone(&listener.handler))
            .collect();
        self.operations.push(MockOperation::DispatchEvent {
            node,
            event: event.to_owned(),
        });
        for handler in handlers {
            handler.borrow_mut()(MockEvent {
                target: node,
                name: event.to_owned(),
            });
        }
    }

    pub fn assert_no_listeners(&self) {
        assert_eq!(
            self.total_listener_count(),
            0,
            "mock DOM still owns event listeners"
        );
    }

    pub fn assert_no_stylesheets(&self) {
        assert!(
            self.stylesheets.is_empty(),
            "mock DOM still owns stylesheets: {:?}",
            self.stylesheets
        );
    }

    pub fn assert_no_detached_nodes(&self) {
        assert_eq!(
            self.live_node_count(),
            1,
            "mock DOM still owns detached nodes"
        );
    }

    pub fn assert_clean(&self) {
        self.assert_no_detached_nodes();
        self.assert_no_listeners();
        self.assert_no_stylesheets();
    }

    fn record(&self, node: MockNode) -> Option<&MockNodeRecord> {
        self.nodes.get(node.0 as usize)?.as_ref()
    }

    fn record_mut(&mut self, node: MockNode) -> &mut MockNodeRecord {
        self.nodes
            .get_mut(node.0 as usize)
            .and_then(Option::as_mut)
            .unwrap_or_else(|| panic!("mock node #{node:?} does not exist"))
    }

    fn allocate(&mut self, kind: NodeKind) -> MockNode {
        let node = MockNode(self.next_node);
        self.next_node = self
            .next_node
            .checked_add(1)
            .expect("mock node ID overflow");
        self.nodes.push(Some(MockNodeRecord {
            parent: None,
            children: Vec::new(),
            kind,
            listeners: Vec::new(),
        }));
        node
    }

    fn detach(&mut self, node: MockNode) {
        if let Some(parent) = self.parent(node) {
            let children = &mut self.record_mut(parent).children;
            if let Some(index) = children.iter().position(|child| *child == node) {
                children.remove(index);
            }
        }
        self.record_mut(node).parent = None;
    }

    fn remove_subtree(&mut self, node: MockNode) {
        let Some(record) = self.record(node) else {
            return;
        };
        let children = record.children.clone();
        for child in children {
            self.remove_subtree(child);
        }
        self.nodes[node.0 as usize] = None;
    }

    fn write_snapshot(&self, node: MockNode, depth: usize, include_ids: bool, output: &mut String) {
        let Some(record) = self.record(node) else {
            return;
        };
        let indent = "  ".repeat(depth);
        if include_ids {
            write!(output, "{indent}#{} ", node.0).expect("writing to String cannot fail");
        } else {
            write!(output, "{indent}").expect("writing to String cannot fail");
        }
        match &record.kind {
            NodeKind::Root => {
                output.push_str("root\n");
                for child in &record.children {
                    self.write_snapshot(*child, depth + 1, include_ids, output);
                }
            }
            NodeKind::Element {
                tag,
                attrs,
                classes,
            } => {
                output.push('<');
                output.push_str(tag);
                if !classes.is_empty() {
                    output.push_str(" class=\"");
                    for (index, class) in classes.iter().enumerate() {
                        if index != 0 {
                            output.push(' ');
                        }
                        output.push_str(class);
                    }
                    output.push('"');
                }
                for (name, value) in attrs {
                    output.push(' ');
                    output.push_str(name);
                    output.push_str("=\"");
                    output.push_str(&escape_attribute(value));
                    output.push('"');
                }
                output.push_str(">\n");
                for child in &record.children {
                    self.write_snapshot(*child, depth + 1, include_ids, output);
                }
                writeln!(output, "{indent}</{tag}>").expect("writing to String cannot fail");
            }
            NodeKind::Text(text) => {
                writeln!(output, "text {text:?}").expect("writing to String cannot fail");
            }
            NodeKind::Comment(text) => {
                writeln!(output, "comment {text:?}").expect("writing to String cannot fail");
            }
        }
    }
}

impl Default for MockDomBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MockDomBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MockDomBackend")
            .field("root", &self.root())
            .field("live_nodes", &self.live_node_count())
            .field("listeners", &self.total_listener_count())
            .field("stylesheets", &self.stylesheets.len())
            .finish()
    }
}

impl crate::Runtime<MockDomBackend> {
    /// Dispatches a mock DOM event and flushes all runtime work after the
    /// backend borrow has been released.
    pub fn dispatch_event(&self, node: MockNode, event: &str) {
        self.dispatch_with(|backend| backend.dispatch(node, event));
    }
}

impl DomBackend for MockDomBackend {
    type Node = MockNode;
    type Event = MockEvent;

    fn create_element(&mut self, tag: &str) -> Self::Node {
        let node = self.allocate(NodeKind::Element {
            tag: tag.to_owned(),
            attrs: BTreeMap::new(),
            classes: BTreeSet::new(),
        });
        self.operations.push(MockOperation::CreateElement {
            node,
            tag: tag.to_owned(),
        });
        node
    }

    fn create_text(&mut self, text: &str) -> Self::Node {
        let node = self.allocate(NodeKind::Text(text.to_owned()));
        self.operations.push(MockOperation::CreateText {
            node,
            text: text.to_owned(),
        });
        node
    }

    fn create_anchor(&mut self) -> Self::Node {
        let node = self.allocate(NodeKind::Comment(String::new()));
        self.operations.push(MockOperation::CreateAnchor { node });
        node
    }

    fn create_comment(&mut self) -> Self::Node {
        let node = self.allocate(NodeKind::Comment(String::new()));
        self.operations.push(MockOperation::CreateComment { node });
        node
    }

    fn set_text(&mut self, node: Self::Node, text: &str) {
        match &mut self.record_mut(node).kind {
            NodeKind::Text(current) | NodeKind::Comment(current) => *current = text.to_owned(),
            _ => panic!("set_text requires a text or comment node"),
        }
        self.operations.push(MockOperation::SetText {
            node,
            text: text.to_owned(),
        });
    }

    fn set_attr(&mut self, node: Self::Node, name: &str, value: &str) {
        let NodeKind::Element { attrs, classes, .. } = &mut self.record_mut(node).kind else {
            panic!("set_attr requires an element node");
        };
        if name == "class" {
            *classes = value.split_whitespace().map(str::to_owned).collect();
        } else {
            attrs.insert(name.to_owned(), value.to_owned());
        }
        self.operations.push(MockOperation::SetAttr {
            node,
            name: name.to_owned(),
            value: value.to_owned(),
        });
    }

    fn remove_attr(&mut self, node: Self::Node, name: &str) {
        let NodeKind::Element { attrs, classes, .. } = &mut self.record_mut(node).kind else {
            panic!("remove_attr requires an element node");
        };
        if name == "class" {
            classes.clear();
        } else {
            attrs.remove(name);
        }
        self.operations.push(MockOperation::RemoveAttr {
            node,
            name: name.to_owned(),
        });
    }

    fn toggle_class(&mut self, node: Self::Node, class_name: &str, active: bool) {
        let NodeKind::Element { classes, .. } = &mut self.record_mut(node).kind else {
            panic!("toggle_class requires an element node");
        };
        if active {
            classes.insert(class_name.to_owned());
        } else {
            classes.remove(class_name);
        }
        self.operations.push(MockOperation::ToggleClass {
            node,
            class_name: class_name.to_owned(),
            active,
        });
    }

    fn append_child(&mut self, parent: Self::Node, child: Self::Node) {
        assert_ne!(parent, child, "a node cannot be its own child");
        self.detach(child);
        self.record_mut(parent).children.push(child);
        self.record_mut(child).parent = Some(parent);
        self.operations
            .push(MockOperation::AppendChild { parent, child });
    }

    fn insert_before(&mut self, parent: Self::Node, child: Self::Node, anchor: Self::Node) {
        assert_ne!(parent, child, "a node cannot be its own child");
        assert_ne!(child, anchor, "a node cannot be inserted before itself");
        self.detach(child);
        let children = &mut self.record_mut(parent).children;
        let anchor_index = children
            .iter()
            .position(|candidate| *candidate == anchor)
            .unwrap_or_else(|| panic!("anchor #{anchor:?} is not a child of #{parent:?}"));
        children.insert(anchor_index, child);
        self.record_mut(child).parent = Some(parent);
        self.operations.push(MockOperation::InsertBefore {
            parent,
            child,
            anchor,
        });
    }

    fn remove_node(&mut self, node: Self::Node) {
        if self.record(node).is_none() {
            return;
        }
        self.detach(node);
        self.remove_subtree(node);
        self.operations.push(MockOperation::RemoveNode { node });
    }

    fn add_event_listener(
        &mut self,
        node: Self::Node,
        event: &str,
        handler: Box<dyn FnMut(Self::Event)>,
    ) {
        let listener_id = self.next_listener;
        self.next_listener = self
            .next_listener
            .checked_add(1)
            .expect("mock listener ID overflow");
        self.record_mut(node).listeners.push(MockListener {
            event: event.to_owned(),
            handler: Rc::new(RefCell::new(handler)),
        });
        self.operations.push(MockOperation::AddEventListener {
            node,
            event: event.to_owned(),
            listener_id,
        });
    }

    fn remove_event_listener(&mut self, node: Self::Node, event: &str) {
        let Some(record) = self.nodes.get_mut(node.0 as usize).and_then(Option::as_mut) else {
            return;
        };
        record.listeners.retain(|listener| listener.event != event);
        self.operations.push(MockOperation::RemoveEventListeners {
            node,
            event: event.to_owned(),
        });
    }

    fn inject_stylesheet(&mut self, id: &str, css: &str) {
        self.stylesheets.insert(id.to_owned(), css.to_owned());
        self.operations.push(MockOperation::InjectStylesheet {
            id: id.to_owned(),
            css: css.to_owned(),
        });
    }

    fn remove_stylesheet(&mut self, id: &str) {
        self.stylesheets.remove(id);
        self.operations
            .push(MockOperation::RemoveStylesheet { id: id.to_owned() });
    }
}

fn escape_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
