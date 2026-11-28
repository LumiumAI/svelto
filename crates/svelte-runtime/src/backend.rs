use std::fmt::Debug;

/// The minimal DOM surface used by generated components.
///
/// Nodes are opaque, stable handles. Implementations may use numeric IDs, GC
/// pointers, or any other `Copy + Eq` representation.
pub trait DomBackend: 'static {
    type Node: Copy + Eq + Debug;
    type Event;

    fn create_element(&mut self, tag: &str) -> Self::Node;
    fn create_text(&mut self, text: &str) -> Self::Node;
    fn create_anchor(&mut self) -> Self::Node;

    fn set_text(&mut self, node: Self::Node, text: &str);
    fn set_attr(&mut self, node: Self::Node, name: &str, value: &str);
    fn remove_attr(&mut self, node: Self::Node, name: &str);
    fn toggle_class(&mut self, node: Self::Node, class_name: &str, active: bool);

    fn append_child(&mut self, parent: Self::Node, child: Self::Node);
    fn insert_before(&mut self, parent: Self::Node, child: Self::Node, anchor: Self::Node);
    fn remove_node(&mut self, node: Self::Node);

    fn add_event_listener(
        &mut self,
        node: Self::Node,
        event: &str,
        handler: Box<dyn FnMut(Self::Event)>,
    );

    fn inject_stylesheet(&mut self, id: &str, css: &str);

    /// Creates an HTML comment node when the backend has a distinct comment
    /// representation. The default preserves compatibility with anchor-only
    /// backends.
    fn create_comment(&mut self) -> Self::Node {
        self.create_anchor()
    }

    /// Removes the listeners registered for `event` on `node`.
    ///
    /// This operation is optional for compatibility with the original trait.
    /// Backends should override it when listener closures need explicit
    /// disposal (for example, WASM closures).
    fn remove_event_listener(&mut self, _node: Self::Node, _event: &str) {}

    /// Removes a previously injected stylesheet. Backends without removable
    /// stylesheets can keep this default.
    fn remove_stylesheet(&mut self, _id: &str) {}
}
