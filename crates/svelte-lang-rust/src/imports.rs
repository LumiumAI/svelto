use syn::UseTree;

use svelte_ast::Span;

use crate::payload::{RustImportKind, RustImportPlan};
pub(crate) fn collect_imports(tree: &UseTree, source: String, span: Span) -> Vec<RustImportPlan> {
    let mut imports = Vec::new();
    visit_tree(tree, &[], &source, span, &mut imports);
    imports
}

fn visit_tree(
    tree: &UseTree,
    prefix: &[String],
    source: &str,
    span: Span,
    output: &mut Vec<RustImportPlan>,
) {
    match tree {
        UseTree::Path(path) => {
            let mut next = prefix.to_vec();
            next.push(path.ident.to_string());
            visit_tree(&path.tree, &next, source, span, output);
        }
        UseTree::Name(name) => {
            let leaf = name.ident.to_string();
            let path = join_path(prefix, &leaf);
            let local = if leaf == "self" {
                prefix.last().cloned().unwrap_or_else(|| "self".to_owned())
            } else {
                leaf.clone()
            };
            output.push(RustImportPlan {
                path,
                name: local,
                alias: None,
                kind: RustImportKind::Named,
                source: source.to_owned(),
                span,
            });
        }
        UseTree::Rename(rename) => {
            let leaf = rename.ident.to_string();
            let local = if rename.rename == "_" {
                "_".to_owned()
            } else {
                rename.rename.to_string()
            };
            let alias = (local != leaf).then(|| local.clone());
            output.push(RustImportPlan {
                path: join_path(prefix, &leaf),
                name: local,
                alias,
                kind: RustImportKind::Named,
                source: source.to_owned(),
                span,
            });
        }
        UseTree::Glob(_) => output.push(RustImportPlan {
            path: prefix.join("::"),
            name: "*".to_owned(),
            alias: None,
            kind: RustImportKind::Glob,
            source: source.to_owned(),
            span,
        }),
        UseTree::Group(group) => {
            for item in &group.items {
                visit_tree(item, prefix, source, span, output);
            }
        }
    }
}

fn join_path(prefix: &[String], leaf: &str) -> String {
    if prefix.is_empty() {
        leaf.to_owned()
    } else {
        format!("{}::{leaf}", prefix.join("::"))
    }
}
