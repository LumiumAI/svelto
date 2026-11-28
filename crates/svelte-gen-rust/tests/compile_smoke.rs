use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use svelte_ast::{CodeGenerator, EmitOptions, LanguageFrontend};
use svelte_gen_rust::RustGenerator;
use svelte_ir::lower;
use svelte_lang_rust::RustFrontend;
use svelte_parser::parse_named;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn generate(name: &str, source: &str) -> String {
    let frontend = RustFrontend::new();
    let parsed = parse_named(source, name, &frontend).unwrap();
    let module_script = parsed
        .ast
        .module_script
        .as_ref()
        .map(|script| script.content.as_str());
    let instance_script = parsed
        .ast
        .instance_script
        .as_ref()
        .map(|script| script.content.as_str());
    let script = frontend
        .analyze_source(
            &parsed.ast.source,
            &parsed.ast.name,
            module_script,
            instance_script,
            &parsed.exprs,
        )
        .unwrap();
    let ir = lower(&parsed.ast, &script).unwrap();
    RustGenerator::default()
        .generate_with_exprs(&ir, &script, &parsed.exprs, &EmitOptions::default())
        .unwrap()
        .files
        .remove(0)
        .contents
}

#[test]
fn generated_fixtures_compile_and_run_against_the_real_runtime() {
    let runtime = svelte_runtime::Runtime::new(svelte_runtime::MockDomBackend::new());
    let _: svelte_runtime::Signal<usize> = runtime.signal(0);

    let directory =
        TempDir(std::env::temp_dir().join(format!("svelte-gen-rust-smoke-{}", std::process::id())));
    let source = directory.0.join("src");
    fs::create_dir_all(&source).unwrap();

    let fixtures = [
        (
            "counter",
            "Counter",
            include_str!("../../../tests/rust/Counter.svelte"),
        ),
        (
            "todo_list",
            "TodoList",
            include_str!("../../../tests/rust/TodoList.svelte"),
        ),
        (
            "dynamic_attrs",
            "DynamicAttrs",
            include_str!("../../../tests/rust/DynamicAttrs.svelte"),
        ),
        (
            "nested_if",
            "NestedIf",
            include_str!("../../../tests/rust/NestedIf.svelte"),
        ),
        (
            "keyed_list",
            "KeyedList",
            include_str!("../../../tests/rust/KeyedList.svelte"),
        ),
        (
            "destructured",
            "Destructured",
            r#"
<script lang="rs">
let mut items = state!(vec![(1_i32, "one".to_string())]);
</script>
<ul>{#each items as (id, name), index}<li>{id}:{name}:{index}</li>{/each}</ul>
"#,
        ),
        (
            "keyed_destructured",
            "KeyedDestructured",
            r#"
<script lang="rs">
let mut items = state!(vec![(1_i32, "one".to_string()), (2_i32, "two".to_string())]);
let rotate = move || items.update(|items| items.rotate_left(1));
</script>
<button onclick={rotate}>Rotate destructured</button>
<ul>{#each items as (id, name) (id)}<li>{name}</li>{/each}</ul>
"#,
        ),
        (
            "child",
            "Child",
            r#"
<script lang="rs">
props! { value: String, label: String, fixed: String }
</script>
<p>{value}:{label}:{fixed}</p>
"#,
        ),
        (
            "parent",
            "Parent",
            r#"
<script lang="rs">
use crate::child as Child;
props! { title: String }
let label = String::from("snapshot");
</script>
<Child value={title} label={label} fixed="static" />
<span>{label}</span>
"#,
        ),
    ];
    for (module, name, fixture) in fixtures {
        fs::write(source.join(format!("{module}.rs")), generate(name, fixture)).unwrap();
    }

    let runtime = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../svelte-runtime")
        .canonicalize()
        .unwrap();
    fs::write(
        directory.0.join("Cargo.toml"),
        format!(
            "[package]\nname = \"svelte-generated-smoke\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\nsvelte-runtime = {{ path = {:?} }}\n",
            runtime
        ),
    )
    .unwrap();
    fs::write(
        source.join("main.rs"),
        r#"
pub mod counter;
pub mod todo_list;
pub mod dynamic_attrs;
pub mod nested_if;
pub mod keyed_list;
pub mod destructured;
pub mod keyed_destructured;
pub mod child;
pub mod parent;

fn find_buttons(rt: &svelte_runtime::Runtime<svelte_runtime::MockDomBackend>) -> Vec<svelte_runtime::MockNode> {
    rt.with_backend(|backend| {
        backend.operations().iter().filter_map(|operation| match operation {
            svelte_runtime::MockOperation::CreateElement { node, tag } if tag == "button" => Some(*node),
            _ => None,
        }).collect()
    })
}

fn list_items(
    rt: &svelte_runtime::Runtime<svelte_runtime::MockDomBackend>,
    list: svelte_runtime::MockNode,
) -> Vec<svelte_runtime::MockNode> {
    rt.with_backend(|backend| {
        backend
            .children(list)
            .iter()
            .filter(|node| backend.tag(**node) == Some("li"))
            .copied()
            .collect()
    })
}

fn first_list_item(
    rt: &svelte_runtime::Runtime<svelte_runtime::MockDomBackend>,
    list: svelte_runtime::MockNode,
) -> svelte_runtime::MockNode {
    list_items(rt, list)[0]
}

fn main() {
    let rt = svelte_runtime::Runtime::new(svelte_runtime::MockDomBackend::new());
    let root = rt.with_backend(|backend| backend.root());
    counter::mount(&rt, root, counter::Props::default());
    rt.dispatch_event(find_buttons(&rt)[0], "click");
    assert!(rt.with_backend(|backend| backend.text_content(root).contains("1 x 2 = 2")));
    rt.dispose();
    rt.with_backend(|backend| backend.assert_clean());

    let rt = svelte_runtime::Runtime::new(svelte_runtime::MockDomBackend::new());
    let root = rt.with_backend(|backend| backend.root());
    todo_list::mount(&rt, root, todo_list::Props::new("Todo".into()));
    let buttons = find_buttons(&rt);
    rt.dispatch_event(buttons[0], "click");
    assert!(rt.with_backend(|backend| backend.snapshot().contains("new item")));
    assert!(rt.with_backend(|backend| backend.snapshot().contains("Have items")));
    rt.dispatch_event(buttons[1], "click");
    assert!(rt.with_backend(|backend| backend.snapshot().contains("Empty")));
    assert!(rt.with_backend(|backend| backend.snapshot().contains("No items")));
    rt.dispose();
    rt.with_backend(|backend| backend.assert_clean());

    let rt = svelte_runtime::Runtime::new(svelte_runtime::MockDomBackend::new());
    let root = rt.with_backend(|backend| backend.root());
    dynamic_attrs::mount(&rt, root, dynamic_attrs::Props::new("Dynamic".into()));
    nested_if::mount(&rt, root, nested_if::Props::default());
    keyed_list::mount(&rt, root, keyed_list::Props::default());
    destructured::mount(&rt, root, destructured::Props::default());
    keyed_destructured::mount(&rt, root, keyed_destructured::Props::default());
    parent::mount(&rt, root, parent::Props::new("Parent".into()));

    let buttons = find_buttons(&rt);
    rt.dispatch_event(buttons[0], "click");
    assert!(rt.with_backend(|backend| backend.snapshot().contains("active extra")));

    rt.dispatch_event(buttons[1], "click");
    assert!(rt.with_backend(|backend| backend.snapshot().contains("outer off")));
    assert!(rt.with_backend(|backend| !backend.snapshot().contains("inner on")));
    rt.dispatch_event(buttons[1], "click");
    assert!(rt.with_backend(|backend| backend.snapshot().contains("inner on")));

    let list = rt.with_backend(|backend| {
        backend.operations().iter().find_map(|operation| match operation {
            svelte_runtime::MockOperation::CreateElement { node, tag } if tag == "ul" => Some(*node),
            _ => None,
        }).unwrap()
    });
    let first = first_list_item(&rt, list);
    let second = list_items(&rt, list)[1];
    assert!(rt.with_backend(|backend| backend.text_content(first).contains("one")));
    rt.dispatch_event(buttons[3], "click");
    assert_eq!(list_items(&rt, list), vec![second, first]);
    assert_eq!(first_list_item(&rt, list), second);
    assert!(rt.with_backend(|backend| backend.text_content(first).contains("one")));
    assert!(rt.with_backend(|backend| backend.text_content(second).contains("two")));

    let lists: Vec<_> = rt.with_backend(|backend| {
        backend.operations().iter().filter_map(|operation| match operation {
            svelte_runtime::MockOperation::CreateElement { node, tag } if tag == "ul" => Some(*node),
            _ => None,
        }).collect()
    });
    let keyed_destructured = list_items(&rt, lists[2]);
    rt.dispatch_event(buttons[4], "click");
    assert_eq!(list_items(&rt, lists[2]), vec![keyed_destructured[1], keyed_destructured[0]]);
    assert!(rt.with_backend(|backend| backend.text_content(keyed_destructured[0]).contains("one")));
    assert!(rt.with_backend(|backend| backend.text_content(keyed_destructured[1]).contains("two")));
    assert!(rt.with_backend(|backend| backend.text_content(root).contains("Parent:snapshot:static")));
    assert!(rt.with_backend(|backend| backend.text_content(root).matches("snapshot").count() >= 2));

    rt.dispose();
    rt.with_backend(|backend| backend.assert_clean());
}
"#,
    )
    .unwrap();

    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let compile = Command::new(&cargo)
        .args(["rustc", "--offline", "--quiet", "--", "-D", "warnings"])
        .current_dir(&directory.0)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "generated code failed to compile with warnings denied:\n{}\n{}",
        String::from_utf8_lossy(&compile.stderr),
        String::from_utf8_lossy(&compile.stdout)
    );

    let executable = directory.0.join(format!(
        "target/debug/svelte-generated-smoke{}",
        std::env::consts::EXE_SUFFIX
    ));
    let output = Command::new(executable).output().unwrap();
    assert!(
        output.status.success(),
        "generated code failed to run:\n{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
}
