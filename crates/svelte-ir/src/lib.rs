//! Lowers the language-agnostic template AST into serializable DOM blueprints.

use std::collections::HashSet;

use svelte_ast::{
    Attribute, BindingIr, CompileError, ComponentIr, Diagnostic, DirectiveKind, DomNodeIr, EventIr,
    ExprId, FragmentIr, Node, NodeId, PropValueIr, RegionIr, ScriptInfo, Severity, SymbolId,
    TemplateAst,
};
use svelte_css::{ScopedCss, scope_css};

/// Validate node references and global node-id uniqueness before emission.
pub fn validate(ir: &ComponentIr) -> Result<(), CompileError> {
    let mut seen = HashSet::new();
    validate_fragment(&ir.root, &mut seen)?;
    if ir.scoped_css.is_some() && ir.scope_class.is_none() {
        return Err(CompileError::new(
            "scoped CSS is present without a component scope class",
        ));
    }
    Ok(())
}

fn validate_fragment(
    fragment: &FragmentIr,
    seen: &mut HashSet<NodeId>,
) -> Result<(), CompileError> {
    let mut local = HashSet::new();
    for node in &fragment.nodes {
        let id = dom_node_id(node);
        if !seen.insert(id) {
            return Err(CompileError::new(format!(
                "duplicate node id {} in ComponentIr",
                id.0
            )));
        }
        local.insert(id);
    }

    for node in &fragment.nodes {
        if let DomNodeIr::Element { children, .. } = node {
            for child in children {
                if !local.contains(child) {
                    return Err(CompileError::new(format!(
                        "element references child node {} outside its fragment",
                        child.0
                    )));
                }
            }
        }
    }
    for binding in &fragment.bindings {
        let target = match binding {
            BindingIr::Text { target, .. }
            | BindingIr::Attr { target, .. }
            | BindingIr::ClassToggle { target, .. }
            | BindingIr::ClassExpr { target, .. } => *target,
        };
        if !local.contains(&target) {
            return Err(CompileError::new(format!(
                "binding targets node {} outside its fragment",
                target.0
            )));
        }
    }
    for event in &fragment.events {
        if !local.contains(&event.target) {
            return Err(CompileError::new(format!(
                "event targets node {} outside its fragment",
                event.target.0
            )));
        }
    }
    for region in &fragment.regions {
        match region {
            RegionIr::If {
                anchor, branches, ..
            } => {
                if !local.contains(anchor) {
                    return Err(CompileError::new(format!(
                        "if region anchor {} is outside its fragment",
                        anchor.0
                    )));
                }
                for (_, _, body) in branches {
                    validate_fragment(body, seen)?;
                }
            }
            RegionIr::Each {
                anchor,
                body,
                fallback,
                ..
            } => {
                if !local.contains(anchor) {
                    return Err(CompileError::new(format!(
                        "each region anchor {} is outside its fragment",
                        anchor.0
                    )));
                }
                validate_fragment(body, seen)?;
                if let Some(fallback) = fallback {
                    validate_fragment(fallback, seen)?;
                }
            }
        }
    }
    Ok(())
}

/// Lower a component and discard non-fatal diagnostics.
pub fn lower(ast: &TemplateAst, script: &ScriptInfo) -> Result<ComponentIr, CompileError> {
    let ir = lower_with_diagnostics(ast, script)?.ir;
    validate(&ir)?;
    Ok(ir)
}

/// Lower a component while retaining CSS and lowering warnings for the driver.
pub fn lower_with_diagnostics(
    ast: &TemplateAst,
    script: &ScriptInfo,
) -> Result<LoweredComponent, CompileError> {
    let scope_class = if ast.styles.is_empty() {
        None
    } else {
        Some(format!("svelte-{}", scope_hash(ast)))
    };

    let scoped_css = scope_class
        .as_deref()
        .map(|scope| scope_styles(ast, scope))
        .transpose()?;

    let mut lowerer = Lowerer {
        script,
        scope_class,
        next_node: 0,
    };
    let root = lowerer.fragment(&ast.body)?.fragment;
    let warnings = scoped_css
        .as_ref()
        .map(|result| result.warnings.clone())
        .unwrap_or_default();

    Ok(LoweredComponent {
        ir: ComponentIr {
            name: ast.name.clone(),
            scope_class: lowerer.scope_class,
            scoped_css: scoped_css.map(|result| result.css),
            root,
        },
        warnings,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoweredComponent {
    pub ir: ComponentIr,
    pub warnings: Vec<Diagnostic>,
}

fn scope_styles(ast: &TemplateAst, scope: &str) -> Result<ScopedCss, CompileError> {
    let mut output = String::new();
    let mut warnings = Vec::new();
    for style in &ast.styles {
        if style.lang.as_deref().is_some_and(|lang| lang != "css") {
            return Err(CompileError {
                diagnostics: vec![svelte_ast::Diagnostic {
                    severity: Severity::Error,
                    code: Some("unsupported-style-language".into()),
                    message: format!(
                        "style lang=\"{}\" is not supported by the built-in CSS pipeline yet",
                        style.lang.as_deref().unwrap_or_default()
                    ),
                    span: Some(style.span),
                }],
            });
        }
        let scoped = scope_css(&style.content, scope)?;
        if !output.is_empty() && !scoped.css.is_empty() {
            output.push('\n');
        }
        output.push_str(&scoped.css);
        warnings.extend(scoped.warnings);
    }
    Ok(ScopedCss {
        css: output,
        warnings,
    })
}

/// FNV-1a is intentionally used instead of DefaultHasher so output is stable
/// across Rust versions and processes.
fn scope_hash(ast: &TemplateAst) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in ast
        .name
        .bytes()
        .chain(std::iter::once(0))
        .chain(ast.source.bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

struct LoweredFragment {
    fragment: FragmentIr,
    top_level: Vec<NodeId>,
}

struct Lowerer<'a> {
    script: &'a ScriptInfo,
    scope_class: Option<String>,
    next_node: u32,
}

impl Lowerer<'_> {
    fn node_id(&mut self) -> NodeId {
        let id = NodeId(self.next_node);
        self.next_node += 1;
        id
    }

    fn deps(&self, expr: ExprId) -> Vec<SymbolId> {
        let mut seen = HashSet::new();
        let mut deps = Vec::new();
        if let Some((_, values)) = self
            .script
            .expr_reads
            .iter()
            .find(|(candidate, _)| *candidate == expr)
        {
            for id in values {
                if seen.insert(*id) {
                    deps.push(*id);
                }
            }
        }
        deps
    }

    fn fragment(&mut self, nodes: &[Node]) -> Result<LoweredFragment, CompileError> {
        let mut fragment = FragmentIr::default();
        let mut top_level = Vec::with_capacity(nodes.len());
        for node in nodes {
            top_level.push(self.node(node, &mut fragment)?);
        }
        Ok(LoweredFragment {
            fragment,
            top_level,
        })
    }

    fn node(&mut self, node: &Node, fragment: &mut FragmentIr) -> Result<NodeId, CompileError> {
        let node_id = match node {
            Node::Element(element) => {
                let id = self.node_id();
                let mut static_attrs = Vec::new();
                let mut static_class = None;
                let mut dynamic_class = None;

                for attribute in &element.attributes {
                    match attribute {
                        Attribute::Static { name, value, .. } => {
                            if name == "class" {
                                static_class =
                                    Some(scoped_class(value, self.scope_class.as_deref()));
                            } else {
                                static_attrs.push((name.clone(), value.clone()));
                            }
                        }
                        Attribute::Expression { name, value, .. }
                        | Attribute::Shorthand { name, value, .. } => {
                            if name == "class" {
                                if dynamic_class.is_some() {
                                    return Err(CompileError::new(
                                        "an element may only have one dynamic class attribute",
                                    ));
                                }
                                dynamic_class = Some(*value);
                            } else {
                                fragment.bindings.push(BindingIr::Attr {
                                    target: id,
                                    name: name.clone(),
                                    expr: *value,
                                    deps: self.deps(*value),
                                });
                            }
                        }
                        Attribute::Event { event, handler, .. } => {
                            fragment.events.push(EventIr {
                                target: id,
                                event_name: event.clone(),
                                handler: *handler,
                            });
                        }
                        Attribute::Directive {
                            kind, name, value, ..
                        } => match kind {
                            DirectiveKind::Class => {
                                let expr = value.ok_or_else(|| {
                                    CompileError::new(format!(
                                        "class directive `class:{name}` requires an expression"
                                    ))
                                })?;
                                fragment.bindings.push(BindingIr::ClassToggle {
                                    target: id,
                                    class_name: name.clone(),
                                    expr,
                                    deps: self.deps(expr),
                                });
                            }
                            DirectiveKind::Style => {
                                let expr = value.ok_or_else(|| {
                                    CompileError::new(format!(
                                        "style directive `style:{name}` requires an expression"
                                    ))
                                })?;
                                fragment.bindings.push(BindingIr::Attr {
                                    target: id,
                                    name: format!("style:{name}"),
                                    expr,
                                    deps: self.deps(expr),
                                });
                            }
                            DirectiveKind::Bind => {
                                return Err(CompileError::new(format!(
                                    "bind:{name} lowering is not implemented in this compiler phase"
                                )));
                            }
                            DirectiveKind::Use => {
                                return Err(CompileError::new(format!(
                                    "use:{name} actions are not implemented in this compiler phase"
                                )));
                            }
                            _ => {
                                return Err(CompileError::new(
                                    "transition/animation directives are not implemented in this compiler phase",
                                ));
                            }
                        },
                        Attribute::Spread { .. } => {
                            return Err(CompileError::new(
                                "spread attributes are not implemented in this compiler phase",
                            ));
                        }
                    }
                }

                let base_class =
                    static_class.unwrap_or_else(|| self.scope_class.clone().unwrap_or_default());
                if let Some(expr) = dynamic_class {
                    if !base_class.is_empty() {
                        static_attrs.push(("class".into(), base_class.clone()));
                    }
                    fragment.bindings.push(BindingIr::ClassExpr {
                        target: id,
                        expr,
                        deps: self.deps(expr),
                        base_class,
                    });
                } else if !base_class.is_empty() {
                    static_attrs.push(("class".into(), base_class));
                }

                let node_index = fragment.nodes.len();
                let children = self.fragment(&element.children)?;
                fragment.nodes.insert(
                    node_index,
                    DomNodeIr::Element {
                        id,
                        tag: element.tag.clone(),
                        static_attrs,
                        children: children.top_level,
                    },
                );
                merge_fragment(fragment, children.fragment);
                id
            }
            Node::Component(component) => {
                let id = self.node_id();
                let mut props = Vec::new();
                for attribute in &component.attributes {
                    match attribute {
                        Attribute::Static { name, value, .. } => {
                            props.push((name.clone(), PropValueIr::Static(value.clone())));
                        }
                        Attribute::Expression { name, value, .. }
                        | Attribute::Shorthand { name, value, .. } => {
                            props.push((name.clone(), PropValueIr::Expr(*value)));
                        }
                        Attribute::Event { event, handler, .. } => {
                            fragment.events.push(EventIr {
                                target: id,
                                event_name: event.clone(),
                                handler: *handler,
                            });
                        }
                        Attribute::Spread { .. } => {
                            return Err(CompileError::new(
                                "component spread props are not implemented in this compiler phase",
                            ));
                        }
                        Attribute::Directive { .. } => {
                            return Err(CompileError::new(
                                "directives on components are not implemented in this compiler phase",
                            ));
                        }
                    }
                }
                if !component.children.is_empty() {
                    return Err(CompileError::new(
                        "component children/snippets are not implemented in this compiler phase",
                    ));
                }
                fragment.nodes.push(DomNodeIr::Component {
                    id,
                    name: component.name.clone(),
                    props,
                });
                id
            }
            Node::Text { value, .. } => {
                let id = self.node_id();
                fragment.nodes.push(DomNodeIr::Text {
                    id,
                    initial: value.clone(),
                });
                id
            }
            Node::Comment { value, .. } => {
                let id = self.node_id();
                fragment.nodes.push(DomNodeIr::Comment {
                    id,
                    value: value.clone(),
                });
                id
            }
            Node::Expression { expr, .. } => {
                let id = self.node_id();
                fragment.nodes.push(DomNodeIr::Text {
                    id,
                    initial: String::new(),
                });
                fragment.bindings.push(BindingIr::Text {
                    target: id,
                    expr: *expr,
                    deps: self.deps(*expr),
                });
                id
            }
            Node::If(if_node) => {
                if if_node.branches.is_empty()
                    || if_node.branches.iter().enumerate().any(|(index, branch)| {
                        branch.condition.is_none() && index + 1 != if_node.branches.len()
                    })
                {
                    return Err(CompileError::at(
                        "if blocks require at least one branch and an else branch may only appear last",
                        if_node.span,
                    ));
                }
                let anchor = self.node_id();
                fragment.nodes.push(DomNodeIr::Anchor { id: anchor });
                let mut branches = Vec::with_capacity(if_node.branches.len());
                for branch in &if_node.branches {
                    let deps = branch
                        .condition
                        .map(|expr| self.deps(expr))
                        .unwrap_or_default();
                    let body = self.fragment(&branch.body)?.fragment;
                    branches.push((branch.condition, deps, body));
                }
                fragment.regions.push(RegionIr::If { anchor, branches });
                anchor
            }
            Node::Each(each) => {
                let anchor = self.node_id();
                fragment.nodes.push(DomNodeIr::Anchor { id: anchor });
                let body = self.fragment(&each.body)?.fragment;
                let fallback = each
                    .fallback
                    .as_deref()
                    .map(|nodes| self.fragment(nodes).map(|lowered| lowered.fragment))
                    .transpose()?;
                let mut deps = self.deps(each.header.iterable);
                if let Some(key) = each.header.key {
                    for dep in self.deps(key) {
                        if !deps.contains(&dep) {
                            deps.push(dep);
                        }
                    }
                }
                fragment.regions.push(RegionIr::Each {
                    anchor,
                    header: each.header.clone(),
                    deps,
                    body,
                    fallback,
                });
                anchor
            }
        };
        Ok(node_id)
    }
}

fn merge_fragment(target: &mut FragmentIr, other: FragmentIr) {
    target.nodes.extend(other.nodes);
    target.bindings.extend(other.bindings);
    target.events.extend(other.events);
    target.regions.extend(other.regions);
}

fn scoped_class(value: &str, scope: Option<&str>) -> String {
    let Some(scope) = scope else {
        return value.to_owned();
    };
    if value.split_whitespace().any(|class| class == scope) {
        value.to_owned()
    } else if value.trim().is_empty() {
        scope.to_owned()
    } else {
        format!("{value} {scope}")
    }
}

fn dom_node_id(node: &DomNodeIr) -> NodeId {
    match node {
        DomNodeIr::Element { id, .. }
        | DomNodeIr::Text { id, .. }
        | DomNodeIr::Comment { id, .. }
        | DomNodeIr::Anchor { id }
        | DomNodeIr::Component { id, .. } => *id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use svelte_ast::{ExprContext, ExprTable, Span, SymbolId};

    fn expr(table: &mut ExprTable, source: &str) -> ExprId {
        table.alloc(Span::new(0, source.len()), source, ExprContext::Text)
    }

    #[test]
    fn preserves_direct_children_and_preorder_node_layout() {
        let ast = TemplateAst {
            name: "Nested".into(),
            source: "<main><span>hi</span><b>there</b></main>".into(),
            span: Span::new(0, 37),
            module_script: None,
            instance_script: None,
            styles: vec![],
            body: vec![Node::Element(svelte_ast::ElementNode {
                id: NodeId(0),
                tag: "main".into(),
                span: Span::new(0, 37),
                attributes: vec![],
                self_closing: false,
                children: vec![
                    Node::Element(svelte_ast::ElementNode {
                        id: NodeId(1),
                        tag: "span".into(),
                        span: Span::new(6, 19),
                        attributes: vec![],
                        self_closing: false,
                        children: vec![Node::Text {
                            span: Span::new(12, 14),
                            value: "hi".into(),
                        }],
                    }),
                    Node::Element(svelte_ast::ElementNode {
                        id: NodeId(2),
                        tag: "b".into(),
                        span: Span::new(19, 32),
                        attributes: vec![],
                        self_closing: false,
                        children: vec![Node::Text {
                            span: Span::new(22, 27),
                            value: "there".into(),
                        }],
                    }),
                ],
            })],
        };
        let ir = lower(&ast, &ScriptInfo::default()).unwrap();
        let ids: Vec<_> = ir.root.nodes.iter().map(dom_node_id).collect();
        assert_eq!(
            ids,
            vec![NodeId(0), NodeId(1), NodeId(2), NodeId(3), NodeId(4)]
        );
        match &ir.root.nodes[0] {
            DomNodeIr::Element { children, .. } => assert_eq!(children, &[NodeId(1), NodeId(3)]),
            other => panic!("unexpected node: {other:?}"),
        }
        match &ir.root.nodes[1] {
            DomNodeIr::Element { children, .. } => assert_eq!(children, &[NodeId(2)]),
            other => panic!("unexpected node: {other:?}"),
        }
    }

    #[test]
    fn preserves_static_comments() {
        let ast = TemplateAst {
            name: "Comments".into(),
            source: "<!-- keep -->".into(),
            span: Span::new(0, 12),
            module_script: None,
            instance_script: None,
            styles: vec![],
            body: vec![Node::Comment {
                span: Span::new(0, 12),
                value: " keep ".into(),
            }],
        };
        let ir = lower(&ast, &ScriptInfo::default()).unwrap();
        assert_eq!(
            ir.root.nodes,
            vec![DomNodeIr::Comment {
                id: NodeId(0),
                value: " keep ".into(),
            }]
        );
    }

    #[test]
    fn dynamic_class_binding_carries_the_scoped_base_class() {
        let mut table = ExprTable::default();
        let value = expr(&mut table, "extra");
        let ast = TemplateAst {
            name: "Classes".into(),
            source: "<div class={extra}></div><style>.x { color: red }</style>".into(),
            span: Span::new(0, 54),
            module_script: None,
            instance_script: None,
            styles: vec![svelte_ast::StyleBlock {
                span: Span::new(22, 53),
                content_span: Span::new(29, 52),
                content: ".x { color: red }".into(),
                lang: None,
            }],
            body: vec![Node::Element(svelte_ast::ElementNode {
                id: NodeId(0),
                tag: "div".into(),
                span: Span::new(0, 21),
                attributes: vec![Attribute::Expression {
                    name: "class".into(),
                    value,
                    span: Span::new(5, 21),
                }],
                children: vec![],
                self_closing: false,
            })],
        };
        let ir = lower(&ast, &ScriptInfo::default()).unwrap();
        let scope = ir.scope_class.unwrap();
        match &ir.root.bindings[0] {
            BindingIr::ClassExpr {
                expr, base_class, ..
            } => {
                assert_eq!(*expr, value);
                assert_eq!(base_class, &scope);
            }
            other => panic!("unexpected binding: {other:?}"),
        }
        match &ir.root.nodes[0] {
            DomNodeIr::Element { static_attrs, .. } => {
                assert_eq!(static_attrs, &[("class".into(), scope)]);
            }
            other => panic!("unexpected node: {other:?}"),
        }
    }

    #[test]
    fn lowers_static_and_reactive_nodes() {
        let mut table = ExprTable::default();
        let value = expr(&mut table, "count");
        let script = ScriptInfo {
            expr_reads: vec![(value, vec![SymbolId(0)])],
            ..ScriptInfo::default()
        };
        let ast = TemplateAst {
            name: "Counter".into(),
            source: "<button class=\"btn\">{count}</button>".into(),
            span: Span::new(0, 34),
            module_script: None,
            instance_script: None,
            styles: vec![],
            body: vec![Node::Element(svelte_ast::ElementNode {
                id: NodeId(99),
                tag: "button".into(),
                span: Span::new(0, 34),
                attributes: vec![Attribute::Static {
                    name: "class".into(),
                    value: "btn".into(),
                    span: Span::new(8, 14),
                }],
                children: vec![Node::Expression {
                    span: Span::new(15, 22),
                    expr: value,
                }],
                self_closing: false,
            })],
        };

        let ir = lower(&ast, &script).unwrap();
        assert_eq!(ir.name, "Counter");
        assert_eq!(ir.root.nodes.len(), 2);
        assert_eq!(ir.root.bindings.len(), 1);
        match &ir.root.nodes[0] {
            DomNodeIr::Element {
                static_attrs,
                children,
                ..
            } => {
                assert_eq!(static_attrs, &[("class".into(), "btn".into())]);
                assert_eq!(children, &[NodeId(1)]);
            }
            other => panic!("unexpected node: {other:?}"),
        }
        assert_eq!(
            ir.root.bindings[0],
            BindingIr::Text {
                target: NodeId(1),
                expr: value,
                deps: vec![SymbolId(0)],
            }
        );
    }

    #[test]
    fn adds_scope_class_to_unclassed_elements_and_scopes_css() {
        let ast = TemplateAst {
            name: "Scoped".into(),
            source: "<main><span>hi</span></main><style>.icon { color: red }</style>".into(),
            span: Span::new(0, 66),
            module_script: None,
            instance_script: None,
            styles: vec![svelte_ast::StyleBlock {
                span: Span::new(36, 65),
                content_span: Span::new(43, 64),
                content: ".icon { color: red }".into(),
                lang: None,
            }],
            body: vec![Node::Element(svelte_ast::ElementNode {
                id: NodeId(0),
                tag: "main".into(),
                span: Span::new(0, 28),
                attributes: vec![],
                children: vec![],
                self_closing: false,
            })],
        };
        let ir = lower(&ast, &ScriptInfo::default()).unwrap();
        let scope = ir.scope_class.unwrap();
        assert!(scope.starts_with("svelte-"));
        assert!(ir.scoped_css.unwrap().contains(&scope));
        match &ir.root.nodes[0] {
            DomNodeIr::Element { static_attrs, .. } => {
                assert_eq!(static_attrs, &[("class".into(), scope)]);
            }
            other => panic!("unexpected node: {other:?}"),
        }
    }

    #[test]
    fn validation_rejects_invalid_child_references() {
        let ir = ComponentIr {
            name: "Invalid".into(),
            scope_class: None,
            scoped_css: None,
            root: FragmentIr {
                nodes: vec![DomNodeIr::Element {
                    id: NodeId(0),
                    tag: "div".into(),
                    static_attrs: vec![],
                    children: vec![NodeId(99)],
                }],
                ..FragmentIr::default()
            },
        };
        let error = validate(&ir).unwrap_err();
        assert!(error.to_string().contains("outside its fragment"));
    }

    #[test]
    fn rejects_else_before_other_if_branches() {
        let ast = TemplateAst {
            name: "Invalid".into(),
            source: "{#if ok}{:else}no{:else if later}maybe{/if}".into(),
            span: Span::new(0, 43),
            module_script: None,
            instance_script: None,
            styles: vec![],
            body: vec![Node::If(svelte_ast::IfNode {
                id: NodeId(0),
                span: Span::new(0, 43),
                branches: vec![
                    svelte_ast::IfBranch {
                        condition: None,
                        span: Span::new(0, 10),
                        body: vec![],
                    },
                    svelte_ast::IfBranch {
                        condition: None,
                        span: Span::new(10, 43),
                        body: vec![],
                    },
                ],
            })],
        };
        let error = lower(&ast, &ScriptInfo::default()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("else branch may only appear last")
        );
    }

    #[test]
    fn lowers_if_and_each_regions() {
        let mut table = ExprTable::default();
        let condition = expr(&mut table, "ok");
        let iterable = expr(&mut table, "items");
        let key = expr(&mut table, "item.id");
        let ast = TemplateAst {
            name: "Flow".into(),
            source: "{#if ok}yes{/if}{#each items as item (item.id)}x{/each}".into(),
            span: Span::new(0, 61),
            module_script: None,
            instance_script: None,
            styles: vec![],
            body: vec![
                Node::If(svelte_ast::IfNode {
                    id: NodeId(0),
                    span: Span::new(0, 18),
                    branches: vec![svelte_ast::IfBranch {
                        condition: Some(condition),
                        span: Span::new(0, 18),
                        body: vec![Node::Text {
                            span: Span::new(9, 12),
                            value: "yes".into(),
                        }],
                    }],
                }),
                Node::Each(svelte_ast::EachNode {
                    id: NodeId(1),
                    span: Span::new(18, 61),
                    header: svelte_ast::EachHeader {
                        iterable,
                        item_pattern: Span::new(30, 34),
                        index_binding: None,
                        key: Some(key),
                    },
                    body: vec![Node::Text {
                        span: Span::new(49, 50),
                        value: "x".into(),
                    }],
                    fallback: None,
                }),
            ],
        };
        let ir = lower(&ast, &ScriptInfo::default()).unwrap();
        assert_eq!(ir.root.regions.len(), 2);
        assert!(matches!(ir.root.regions[0], RegionIr::If { .. }));
        assert!(matches!(ir.root.regions[1], RegionIr::Each { .. }));
    }
}
