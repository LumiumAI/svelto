//! Language-agnostic, serializable contracts for the Svelte compiler.
//!
//! This crate deliberately depends only on `serde`. Host-language syntax and
//! target-runtime details must stay behind the frontend/generator seams.

mod error;
mod expr;
mod frontend;
mod generator;
mod ir;
mod script;
mod template;

pub use error::{CompileError, Diagnostic, ParseError, Severity};
pub use expr::{ExprContext, ExprId, ExprTable, Expression};
pub use frontend::{EachHeader, LanguageFrontend, LexerSpec};
pub use generator::{CodeGenerator, EmitOptions, GeneratedFile, GeneratedOutput, RenderMode};
pub use ir::{BindingIr, ComponentIr, DomNodeIr, EventIr, FragmentIr, PropValueIr, RegionIr};
pub use script::{ReactiveKind, ReactiveSymbol, ScriptInfo, SymbolId};
pub use template::{
    Attribute, ComponentNode, DirectiveKind, EachNode, ElementNode, IfBranch, IfNode, Node, NodeId,
    ParsedComponent, ScriptBlock, Span, StyleBlock, TemplateAst,
};

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{
        ComponentIr, DomNodeIr, EmitOptions, ExprId, FragmentIr, GeneratedOutput, NodeId,
        RenderMode, ScriptInfo,
    };

    #[test]
    fn component_ir_round_trips_through_json() {
        let ir = ComponentIr {
            name: "Counter".into(),
            scope_class: Some("svelte-1234".into()),
            scoped_css: Some(".btn.svelte-1234 { color: red }".into()),
            root: FragmentIr {
                nodes: vec![
                    DomNodeIr::Element {
                        id: NodeId(0),
                        tag: "button".into(),
                        static_attrs: vec![("class".into(), "btn svelte-1234".into())],
                        children: vec![NodeId(1)],
                    },
                    DomNodeIr::Comment {
                        id: NodeId(1),
                        value: " keep ".into(),
                    },
                ],
                bindings: vec![crate::BindingIr::ClassExpr {
                    target: NodeId(0),
                    expr: ExprId(0),
                    deps: vec![crate::SymbolId(0)],
                    base_class: "btn svelte-1234".into(),
                }],
                events: vec![],
                regions: vec![],
            },
        };
        let encoded = serde_json::to_vec(&ir).unwrap();
        let decoded: ComponentIr = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, ir);
    }

    #[test]
    fn expression_table_rejects_non_contiguous_ids() {
        let mut table = crate::ExprTable::default();
        table.alloc(crate::Span::new(0, 1), "x", crate::ExprContext::Text);
        table.expressions[0].id = ExprId(9);
        assert!(table.get(ExprId(0)).is_none());
        let error = table.validate().unwrap_err();
        assert!(error.to_string().contains("expected 0"));
    }

    #[test]
    fn script_info_rejects_unknown_and_duplicate_references() {
        let mut table = crate::ExprTable::default();
        let expr = table.alloc(crate::Span::new(0, 1), "x", crate::ExprContext::Text);
        let script = ScriptInfo {
            lang_id: "test".into(),
            expr_reads: vec![(expr, vec![crate::SymbolId(0)])],
            ..ScriptInfo::default()
        };
        let error = script.validate(&table).unwrap_err();
        assert!(error.to_string().contains("unknown reactive symbol"));

        let script = ScriptInfo {
            lang_id: "test".into(),
            expr_reads: vec![(expr, vec![]), (expr, vec![])],
            ..ScriptInfo::default()
        };
        let error = script.validate(&table).unwrap_err();
        assert!(error.to_string().contains("duplicate expr_reads"));
    }

    #[test]
    fn opaque_host_data_and_boundary_types_round_trip() {
        let script = ScriptInfo {
            lang_id: "rs".into(),
            host_data: vec![0, 1, 2, 255],
            expr_reads: vec![(ExprId(7), vec![crate::SymbolId(3)])],
            ..ScriptInfo::default()
        };
        let value: Value = serde_json::to_value(&script).unwrap();
        assert_eq!(value["host_data"], json!([0, 1, 2, 255]));
        let decoded: ScriptInfo = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, script);

        let options = EmitOptions {
            mode: RenderMode::Ssr,
            module_name: "counter".into(),
            emit_source_maps: true,
        };
        let output = GeneratedOutput::default();
        assert_eq!(
            serde_json::from_value::<EmitOptions>(serde_json::to_value(&options).unwrap()).unwrap(),
            options
        );
        assert_eq!(
            serde_json::from_value::<GeneratedOutput>(serde_json::to_value(&output).unwrap())
                .unwrap(),
            output
        );
    }
}
